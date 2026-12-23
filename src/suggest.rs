//! Label names offered while typing `#` in the input.

use gpui_kit::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, deferred, div,
    prelude::FluentBuilder as _,
};

use crate::{INBOX_LABEL, Sumi, palette::Palette, settings::dp};

pub const SUGGESTING_CONTEXT: &str = "Suggesting";
const MAX_SUGGESTIONS: usize = 6;

gpui_kit::actions!(
    suggest,
    [AcceptSuggestion, NextSuggestion, PreviousSuggestion]
);

/// The label being typed at the end of `text`, without its `#`.
fn typed_label(text: &str) -> Option<&str> {
    let word = text.rsplit(char::is_whitespace).next()?;
    word.strip_prefix('#')
}

/// Labels that start with what is typed come first, then the ones that contain it.
pub fn suggestions(text: &str, labels: &[String]) -> Vec<String> {
    let Some(typed) = typed_label(text) else {
        return Vec::new();
    };
    let typed = typed.to_lowercase();
    let candidates = labels.iter().filter(|label| label.as_str() != INBOX_LABEL);
    let (mut starting, containing): (Vec<_>, Vec<_>) = candidates
        .filter(|label| label.to_lowercase().contains(&typed))
        .partition(|label| label.to_lowercase().starts_with(&typed));
    // A name that is already complete needs no help.
    if starting.len() == 1 && starting[0].to_lowercase() == typed && containing.is_empty() {
        return Vec::new();
    }
    starting.extend(containing);
    starting
        .into_iter()
        .take(MAX_SUGGESTIONS)
        .cloned()
        .collect()
}

/// `text` with the label being typed replaced by `label`, ready for the next word.
fn complete(text: &str, label: &str) -> String {
    let start = text.rfind('#').unwrap_or(text.len());
    format!("{}#{label} ", &text[..start])
}

impl Sumi {
    /// The labels of the repository, and those in the list, which is there sooner.
    pub fn known_labels(&self) -> Vec<String> {
        let mut labels = self.labels.clone();
        for issue in self.issues.iter().flatten() {
            for label in &issue.labels {
                if !labels.contains(&label.name) {
                    labels.push(label.name.clone());
                }
            }
        }
        labels
    }

    pub fn suggestions(&self, cx: &gpui_kit::App) -> Vec<String> {
        let mut labels = self.known_labels();
        labels.sort_by_key(|label| label.to_lowercase());
        suggestions(&self.input.read(cx).value(), &labels)
    }

    pub fn accept_suggestion(
        &mut self,
        _: &AcceptSuggestion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let suggestions = self.suggestions(cx);
        if let Some(label) = suggestions.get(self.suggestion).cloned() {
            self.use_suggestion(&label, window, cx);
        }
    }

    fn use_suggestion(&mut self, label: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = complete(&self.input.read(cx).value(), label);
        self.input.update(cx, |input, cx| {
            input.replace_all(text, window, cx);
            input.focus(window, cx);
        });
        self.suggestion = 0;
        cx.notify();
    }

    pub fn next_suggestion(&mut self, _: &NextSuggestion, _: &mut Window, cx: &mut Context<Self>) {
        let last = self.suggestions(cx).len().saturating_sub(1);
        self.suggestion = (self.suggestion + 1).min(last);
        cx.notify();
    }

    pub fn previous_suggestion(
        &mut self,
        _: &PreviousSuggestion,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.suggestion = self.suggestion.saturating_sub(1);
        cx.notify();
    }

    /// Drawn over the list, right under the input.
    pub fn render_suggestions(
        &self,
        suggestions: Vec<String>,
        colors: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let rows = suggestions.into_iter().enumerate().map(|(index, label)| {
            div()
                .id(("suggestion", index))
                .px(dp(10.))
                .py(dp(5.))
                .rounded(dp(5.))
                .cursor_pointer()
                .when(index == self.suggestion, |row| row.bg(colors.selection))
                .hover(|row| row.bg(colors.selection))
                .child(format!("#{label}"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.use_suggestion(&label, window, cx);
                }))
        });
        deferred(
            div()
                .absolute()
                .top_full()
                .left(dp(44.))
                .min_w(dp(200.))
                .p_1()
                .border_1()
                .border_color(colors.line)
                .rounded(dp(8.))
                .bg(colors.background)
                .shadow_md()
                .children(rows),
        )
        .with_priority(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_offered_for_the_last_word() {
        let labels: Vec<String> = ["dev", "docs", "inbox", "web-dev", "ops"]
            .map(Into::into)
            .into();
        assert_eq!(
            suggestions("fix it #d", &labels),
            ["dev", "docs", "web-dev"]
        );
        assert_eq!(suggestions("#DE", &labels), ["dev", "web-dev"]);
        assert_eq!(
            suggestions("fix #", &labels),
            ["dev", "docs", "web-dev", "ops"]
        );
        assert!(suggestions("fix #ops", &labels).is_empty());
        assert!(suggestions("#dev fix", &labels).is_empty());
        assert!(suggestions("fix it", &labels).is_empty());
        assert_eq!(complete("fix it #d", "docs"), "fix it #docs ");
    }
}
