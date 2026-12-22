//! Narrows the list to the todos whose title or labels contain every word typed after `/`.

use gpui_kit::{
    Context, InteractiveElement as _, ParentElement as _, Styled as _, Window,
    component::{Sizable as _, input::Input},
    div,
};

use crate::{Row, Sumi, palette::Palette, settings::dp};

pub const SEARCH_CONTEXT: &str = "Search";

gpui_kit::actions!(search, [StartSearch, EndSearch]);

pub fn matches(row: &Row, query: &str) -> bool {
    let text = format!("{} {}", row.title, row.labels.join(" ")).to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| text.contains(word.trim_start_matches('#')))
}

impl Sumi {
    pub fn start_search(&mut self, _: &StartSearch, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_title(window, cx);
        self.searching = true;
        self.search
            .update(cx, |search, cx| search.focus(window, cx));
        cx.notify();
    }

    /// Shows the whole list again, keeping the todo that was selected.
    pub fn end_search(&mut self, _: &EndSearch, window: &mut Window, cx: &mut Context<Self>) {
        let search = self.search.clone();
        self.keeping_selection(|this| {
            this.searching = false;
            search.update(cx, |search, cx| search.set_value("", window, cx));
            this.query_cache = String::new();
        });
        window.focus(&self.list_focus, cx);
        cx.notify();
    }

    pub fn render_search(&self, colors: Palette) -> gpui_kit::Div {
        div()
            .mx(dp(20.))
            .mb_2()
            .px_2()
            .border_1()
            .border_color(colors.line)
            .rounded(dp(6.))
            .key_context(SEARCH_CONTEXT)
            .child(Input::new(&self.search).appearance(false).small())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_word_has_to_match() {
        let row = |title: &str, labels: &str| Row {
            number: Some(1),
            draft: None,
            title: title.to_string().into(),
            labels: labels
                .split_whitespace()
                .map(|l| l.to_string().into())
                .collect(),
            priority: false,
            due: None,
            created: None,
            closed: None,
            mark: crate::Mark::Todo { priority: false },
        };
        assert!(matches(&row("Buy Milk", "home"), "milk"));
        assert!(matches(&row("Buy milk", "home"), "#home buy"));
        assert!(!matches(&row("Buy milk", "home"), "milk dev"));
        assert!(matches(&row("牛乳を買う", ""), "牛乳"));
    }
}
