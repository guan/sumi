/// Languages in `locales/app.yml`.
const LANGUAGES: [&str; 2] = ["en", "ja"];

/// `SUMI_LANG` if set, or else the first language set in the OS that the app has.
pub fn current() -> &'static str {
    choose(
        std::env::var("SUMI_LANG")
            .into_iter()
            .chain(sys_locale::get_locales()),
    )
}

fn choose(preferred: impl IntoIterator<Item = String>) -> &'static str {
    preferred
        .into_iter()
        .find_map(|locale| {
            let language = locale.split(['-', '_', '.']).next()?.to_lowercase();
            LANGUAGES.into_iter().find(|known| *known == language)
        })
        .unwrap_or("en")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_known_language_is_used() {
        let choose = |locales: &[&str]| choose(locales.iter().map(|locale| locale.to_string()));
        assert_eq!(choose(&["ja-JP", "en-US"]), "ja");
        assert_eq!(choose(&["en_US.UTF-8", "ja"]), "en");
        assert_eq!(choose(&["", "fr-FR", "ja-JP"]), "ja");
        assert_eq!(choose(&["fr-FR"]), "en");
        assert_eq!(choose(&[]), "en");
    }

    #[test]
    fn every_text_exists_in_every_language() {
        let sources = [
            include_str!("auth.rs"),
            include_str!("drafts.rs"),
            include_str!("github.rs"),
            include_str!("guide.rs"),
            include_str!("main.rs"),
            include_str!("storage.rs"),
        ]
        .concat();
        let placeholders = |text: &str| {
            let mut names: Vec<_> = text
                .split("%{")
                .skip(1)
                .map(|rest| rest.split('}').next().unwrap().to_string())
                .collect();
            names.sort();
            names.dedup();
            names
        };

        let mut texts: Vec<(&str, Vec<(&str, &str)>)> = Vec::new();
        for line in include_str!("../locales/app.yml").lines().skip(1) {
            if let Some(text) = line.strip_prefix("  ") {
                texts
                    .last_mut()
                    .unwrap()
                    .1
                    .push(text.split_once(": ").unwrap());
            } else if let Some(key) = line.strip_suffix(':') {
                texts.push((key, Vec::new()));
            }
        }
        for (key, translations) in &texts {
            let languages: Vec<_> = translations.iter().map(|(language, _)| *language).collect();
            assert_eq!(languages, LANGUAGES, "{key}");
            for (_, text) in translations {
                assert_eq!(placeholders(text), placeholders(translations[0].1), "{key}");
            }
            assert!(sources.contains(&format!("\"{key}\"")), "{key} is unused");
        }
        for rest in sources.split("tr!(").skip(1) {
            if let Some(rest) = rest.trim_start().strip_prefix('"') {
                let key = rest.split('"').next().unwrap();
                assert!(
                    texts.iter().any(|(known, _)| *known == key),
                    "{key} is missing"
                );
            }
        }
    }
}
