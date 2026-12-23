//! Due dates: the "Target date" issue field, written as `@fri` or `@12/20` in the input.

use jiff::{Timestamp, ToSpan as _, ZonedDateTime, civil::Date, tz::TimeZone};

/// The name GitHub gives the date field in its starter set, so the same field works on GitHub.
pub const FIELD: &str = "Target date";
/// Starts a due date in the input, like `#` starts a label.
pub const MARK: char = '@';

pub fn today() -> Date {
    ZonedDateTime::now().date()
}

/// `@date` words become the due date (the last one wins). Words that are not dates stay.
pub fn split(text: &str, today: Date) -> (String, Option<Date>) {
    let mut due = None;
    let mut words = Vec::new();
    for word in text.split_whitespace() {
        match word.strip_prefix(MARK).and_then(|when| parse(when, today)) {
            Some(date) => due = Some(date),
            None => words.push(word),
        }
    }
    if due.is_none() {
        return (text.to_string(), None);
    }
    (words.join(" "), due)
}

/// Reads `today`, `tomorrow`, a weekday, `+3` (days), `+2w`, `12/20` or `2026-12-20`, in
/// English or Japanese. A weekday or a month and day without a year means the next one.
pub fn parse(text: &str, today: Date) -> Option<Date> {
    let text = text.trim().to_lowercase();
    let text = text.trim_end_matches("曜日").trim_end_matches('曜');
    match text {
        "today" | "tod" | "今日" | "きょう" => return Some(today),
        "tomorrow" | "tom" | "tmr" | "明日" | "あした" => {
            return today.checked_add(1.day()).ok();
        }
        _ => {}
    }
    if let Some(weekday) = weekday(text) {
        let ahead = (weekday - today.weekday().to_monday_zero_offset() + 6) % 7 + 1;
        return today.checked_add(i64::from(ahead).days()).ok();
    }
    if let Some(span) = text.strip_prefix('+') {
        let (count, weeks) = match span.strip_suffix(['w', '週']) {
            Some(count) => (count, true),
            None => (span.trim_end_matches(['d', '日']), false),
        };
        let count: i64 = count.parse().ok().filter(|count| *count <= 3650)?;
        let days = if weeks { count * 7 } else { count };
        return today.checked_add(days.days()).ok();
    }
    if let Ok(date) = text.parse::<Date>() {
        return Some(date);
    }
    let (month, day) = text.split_once(['/', '-'])?;
    let (month, day) = (month.parse().ok()?, day.parse().ok()?);
    let this_year = Date::new(today.year(), month, day).ok()?;
    if this_year >= today {
        Some(this_year)
    } else {
        Date::new(today.year() + 1, month, day).ok()
    }
}

/// Monday is 0.
fn weekday(text: &str) -> Option<i8> {
    const ENGLISH: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
    const JAPANESE: [&str; 7] = ["月", "火", "水", "木", "金", "土", "日"];
    let english = (text.len() >= 2).then(|| ENGLISH.iter().position(|day| text.starts_with(day)));
    let index = english
        .flatten()
        .or_else(|| JAPANESE.iter().position(|day| text == *day))?;
    i8::try_from(index).ok()
}

/// How a due date reads in the list, and whether it has passed.
pub fn describe(due: Date, today: Date) -> (String, bool) {
    let days = (due - today).get_days();
    let text = match days {
        0 => tr!("due.today"),
        1 => tr!("due.tomorrow"),
        -1 => tr!("due.yesterday"),
        2..=6 => weekday_name(due),
        _ => numeric(due, today),
    };
    (text, days < 0)
}

fn numeric(date: Date, today: Date) -> String {
    if date.year() == today.year() {
        format!("{}/{}", date.month(), date.day())
    } else {
        format!("{}/{}/{}", date.year(), date.month(), date.day())
    }
}

/// The local date of a time from GitHub, like `2026-04-02T01:23:45Z`.
pub fn local_date(time: &str) -> Option<Date> {
    let time: Timestamp = time.parse().ok()?;
    Some(time.to_zoned_datetime(TimeZone::system()).date())
}

pub fn created(date: Date, today: Date) -> String {
    let (day, weekday) = (numeric(date, today), weekday_name(date));
    tr!("list.created", date = day, weekday = weekday)
}

pub fn closed(date: Date, today: Date) -> String {
    let (day, weekday) = (numeric(date, today), weekday_name(date));
    tr!("list.closed", date = day, weekday = weekday)
}

/// How long ago a todo was created, and whether that is a month or more. `None` on the same day.
pub fn age(created: Date, today: Date) -> Option<(String, bool)> {
    let days = (today - created).get_days();
    if days <= 0 {
        return None;
    }
    let months = (i32::from(today.year()) - i32::from(created.year())) * 12
        + i32::from(today.month())
        - i32::from(created.month())
        - i32::from(today.day() < created.day());
    Some(match months {
        0 => (tr!("list.age_days", count = days), false),
        1..=11 => (tr!("list.age_months", count = months), true),
        _ => (tr!("list.age_years", count = months / 12), true),
    })
}

fn weekday_name(date: Date) -> String {
    match date.weekday().to_monday_zero_offset() {
        0 => tr!("due.mon"),
        1 => tr!("due.tue"),
        2 => tr!("due.wed"),
        3 => tr!("due.thu"),
        4 => tr!("due.fri"),
        5 => tr!("due.sat"),
        _ => tr!("due.sun"),
    }
}

/// For editing: the shortest text that `parse` reads back as the same date.
pub fn short(due: Date, today: Date) -> String {
    if due.year() == today.year() {
        format!("{}/{}", due.month(), due.day())
    } else {
        due.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    // A Friday.
    const TODAY: Date = date(2026, 12, 18);

    #[test]
    fn words_become_dates() {
        let cases = [
            ("today", date(2026, 12, 18)),
            ("明日", date(2026, 12, 19)),
            ("fri", date(2026, 12, 25)),
            ("Monday", date(2026, 12, 21)),
            ("月", date(2026, 12, 21)),
            ("土曜日", date(2026, 12, 19)),
            ("+3", date(2026, 12, 21)),
            ("+2w", date(2027, 1, 1)),
            ("12/20", date(2026, 12, 20)),
            ("1/5", date(2027, 1, 5)),
            ("12/18", date(2026, 12, 18)),
            ("2027-03-01", date(2027, 3, 1)),
        ];
        for (text, expected) in cases {
            assert_eq!(parse(text, TODAY), Some(expected), "{text}");
        }
        for text in ["", "m", "soon", "13/1", "2/30", "+x", "+99999"] {
            assert_eq!(parse(text, TODAY), None, "{text}");
        }
    }

    #[test]
    fn the_due_word_is_taken_out_of_the_text() {
        assert_eq!(
            split("本を返す @金 #home", TODAY),
            ("本を返す #home".into(), Some(date(2026, 12, 25)))
        );
        assert_eq!(split("a@b.c @later", TODAY), ("a@b.c @later".into(), None));
        assert_eq!(split("a  b", TODAY), ("a  b".into(), None));
    }

    #[test]
    fn near_dates_read_as_words() {
        let read = |due| describe(due, TODAY);
        assert_eq!(read(date(2026, 12, 18)), ("Today".into(), false));
        assert_eq!(read(date(2026, 12, 17)), ("Yesterday".into(), true));
        assert_eq!(read(date(2026, 12, 21)), ("Mon".into(), false));
        assert_eq!(read(date(2026, 12, 30)), ("12/30".into(), false));
        assert_eq!(read(date(2026, 11, 2)), ("11/2".into(), true));
        assert_eq!(read(date(2027, 1, 2)), ("2027/1/2".into(), false));
        assert_eq!(short(date(2027, 1, 2), TODAY), "2027-01-02");
        assert_eq!(
            parse(&short(date(2026, 12, 30), TODAY), TODAY),
            Some(date(2026, 12, 30))
        );
    }

    #[test]
    fn age_counts_whole_months() {
        let age = |created| age(created, TODAY).map(|(_, old)| old);
        assert_eq!(age(date(2026, 12, 18)), None);
        assert_eq!(age(date(2026, 12, 17)), Some(false));
        assert_eq!(age(date(2026, 11, 19)), Some(false));
        assert_eq!(age(date(2026, 11, 18)), Some(true));
        assert_eq!(age(date(2024, 12, 19)), Some(true));
        // The clock of this computer may be behind.
        assert_eq!(age(date(2026, 12, 19)), None);
    }
}
