// gpui-kit macros refer to `gpui::`, so provide an alias.
extern crate gpui_kit as gpui;

mod github;

use std::sync::Arc;

use github::{Issue, State};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    input::{Input, InputEvent, InputState},
    tab::{Tab, TabBar},
    tag::Tag,
};
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, TaskExt as _,
    TitlebarOptions, Window, WindowBounds, WindowOptions, div, px, size,
};

/// Label for todos that have not been triaged yet.
const INBOX_LABEL: &str = "inbox";

type Fetch = Arc<dyn Fn() -> Result<Vec<Issue>, String> + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
    Inbox,
    Open,
    Done,
}

impl View {
    const ALL: [Self; 3] = [Self::Inbox, Self::Open, Self::Done];

    fn of(issue: &Issue) -> Self {
        match issue.state {
            State::Closed => Self::Done,
            State::Open if issue.has_label(INBOX_LABEL) => Self::Inbox,
            State::Open => Self::Open,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Inbox => "Inbox",
            Self::Open => "Open",
            Self::Done => "完了",
        }
    }
}

struct Sumi {
    input: Entity<InputState>,
    /// Added todos. Sending is not implemented yet, so they live only in memory.
    unsent: Vec<SharedString>,
    /// `None` until the first successful fetch.
    issues: Option<Vec<Issue>>,
    view: View,
    loading: bool,
    error: Option<SharedString>,
    fetch: Fetch,
    _subscription: Subscription,
}

impl Sumi {
    fn new(fetch: Fetch, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("やることを書いてEnter"));
        let subscription = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.add(window, cx);
            }
        });
        input.update(cx, |input, cx| input.focus(window, cx));

        let mut this = Self {
            input,
            unsent: Vec::new(),
            issues: None,
            view: View::Inbox,
            loading: false,
            error: None,
            fetch,
            _subscription: subscription,
        };
        this.reload(cx);
        this
    }

    /// Refetches the list in the background. On failure, keeps the current list and shows the error.
    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        cx.notify();

        let fetch = self.fetch.clone();
        let result = cx.background_executor().spawn(async move { fetch() });
        cx.spawn(async move |this, cx| {
            let result = result.await;
            this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(issues) => {
                        this.issues = Some(issues);
                        this.error = None;
                    }
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn issues_in(&self, view: View) -> impl Iterator<Item = &Issue> {
        self.issues
            .iter()
            .flatten()
            .filter(move |issue| View::of(issue) == view)
    }

    fn tab_label(&self, view: View) -> String {
        // Only recent done issues are fetched, so a count would be misleading.
        if self.issues.is_none() || view == View::Done {
            view.name().into()
        } else {
            format!("{} {}", view.name(), self.issues_in(view).count())
        }
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.input.read(cx).value().trim().to_string();
        if !title.is_empty() {
            self.unsent.insert(0, title.into());
            // Make the added todo visible.
            self.view = View::Inbox;
            self.input
                .update(cx, |input, cx| input.set_value("", window, cx));
            cx.notify();
        }
        // Keep typing possible after adding with the button.
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }
}

impl Render for Sumi {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;

        let row = || {
            div()
                .h_flex()
                .gap_2()
                .py_2()
                .border_b_1()
                .border_color(border)
        };
        let mut rows = Vec::new();
        if self.view == View::Inbox {
            rows.extend(self.unsent.iter().map(|title| {
                row()
                    .child(div().flex_1().min_w_0().child(title.clone()))
                    .child(Tag::warning().outline().small().child("未送信"))
            }));
        }
        rows.extend(self.issues_in(self.view).map(|issue| {
            row()
                .child(div().flex_1().min_w_0().child(issue.title.clone()))
                .children(
                    issue
                        .labels
                        .iter()
                        .filter(|label| label.name != INBOX_LABEL)
                        .map(|label| Tag::secondary().small().child(label.name.clone())),
                )
        }));
        let placeholder = rows.is_empty().then(|| {
            let text = match (&self.issues, self.loading) {
                (Some(_), _) => "ありません",
                (None, true) => "読み込み中…",
                (None, false) => "まだ読み込めていません",
            };
            div().py_2().text_color(muted).child(text)
        });

        div()
            .v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.input)))
                    .child(
                        Button::new("add")
                            .primary()
                            .label("追加")
                            .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                    ),
            )
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .child(
                        div().flex_1().child(
                            TabBar::new("views")
                                .underline()
                                .selected_index(self.view as usize)
                                .children(
                                    View::ALL.map(|view| Tab::new().label(self.tab_label(view))),
                                )
                                .on_click(cx.listener(|this, index: &usize, _, cx| {
                                    this.view = View::ALL[*index];
                                    cx.notify();
                                })),
                        ),
                    )
                    .child(
                        Button::new("reload")
                            .ghost()
                            .small()
                            .label("再読み込み")
                            .loading(self.loading)
                            .disabled(self.loading)
                            .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                    ),
            )
            .children(
                self.error
                    .clone()
                    .map(|error| div().text_sm().text_color(danger).child(error)),
            )
            .child(
                div()
                    // Keep a separate scroll position for each tab.
                    .id(self.view.name())
                    .v_flex()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(placeholder)
                    .children(rows),
            )
    }
}

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);

            // On macOS the app outlives its last window, so quit explicitly.
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            let options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(None, size(px(480.), px(640.)), cx)),
                titlebar: Some(TitlebarOptions {
                    title: Some("sumi".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            let fetch: Fetch = Arc::new(|| github::fetch_issues(&github::repo_from_env()?));
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| Sumi::new(fetch, window, cx))
            })
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use gpui_kit::{TestAppContext, VisualTestContext, component::Root};

    fn open(cx: &mut TestAppContext) -> (Entity<Sumi>, &mut VisualTestContext) {
        open_with(Arc::new(|| Ok(Vec::new())), cx)
    }

    fn open_with(fetch: Fetch, cx: &mut TestAppContext) -> (Entity<Sumi>, &mut VisualTestContext) {
        cx.update(gpui_kit::init);
        let mut sumi = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| Sumi::new(fetch, window, cx));
            sumi = Some(view.clone());
            Root::new(view, window, cx)
        });
        (sumi.unwrap(), cx)
    }

    #[gpui_kit::test]
    fn enter_adds_typed_text_and_clears_input(cx: &mut TestAppContext) {
        let (sumi, cx) = open(cx);

        cx.simulate_input("牛乳を買う");
        cx.simulate_keystrokes("enter");
        cx.simulate_input("second");
        cx.simulate_keystrokes("enter");

        sumi.read_with(cx, |sumi, cx| {
            assert_eq!(sumi.unsent, ["second", "牛乳を買う"]);
            assert_eq!(sumi.input.read(cx).value(), "");
        });
    }

    #[gpui_kit::test]
    fn blank_text_is_not_added(cx: &mut TestAppContext) {
        let (sumi, cx) = open(cx);

        cx.simulate_input("  ");
        cx.simulate_keystrokes("enter");

        sumi.read_with(cx, |sumi, _| assert!(sumi.unsent.is_empty()));
    }

    fn issues() -> Vec<Issue> {
        serde_json::from_str(
            r#"[
                {"number": 3, "title": "a", "state": "open", "labels": [{"name": "inbox"}]},
                {"number": 2, "title": "b", "state": "open", "labels": [{"name": "dev"}]},
                {"number": 1, "title": "c", "state": "closed", "labels": [{"name": "inbox"}]}
            ]"#,
        )
        .unwrap()
    }

    #[gpui_kit::test]
    fn loads_issues_on_start_and_splits_them(cx: &mut TestAppContext) {
        let (sumi, cx) = open_with(Arc::new(|| Ok(issues())), cx);
        cx.run_until_parked();

        sumi.read_with(cx, |sumi, _| {
            let numbers = |view| {
                sumi.issues_in(view)
                    .map(|issue| issue.number)
                    .collect::<Vec<_>>()
            };
            assert!(!sumi.loading);
            assert_eq!(numbers(View::Inbox), [3]);
            assert_eq!(numbers(View::Open), [2]);
            assert_eq!(numbers(View::Done), [1]);
        });
    }

    #[gpui_kit::test]
    fn failed_reload_keeps_list_and_next_success_clears_error(cx: &mut TestAppContext) {
        let calls = AtomicUsize::new(0);
        let fetch: Fetch = Arc::new(move || match calls.fetch_add(1, Ordering::SeqCst) {
            1 => Err("失敗".into()),
            _ => Ok(issues()),
        });
        let (sumi, cx) = open_with(fetch, cx);
        cx.run_until_parked();

        sumi.update(cx, |sumi, cx| sumi.reload(cx));
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(sumi.error.as_deref(), Some("失敗"));
            assert_eq!(sumi.issues.as_ref().unwrap().len(), 3);
        });

        sumi.update(cx, |sumi, cx| sumi.reload(cx));
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| assert!(sumi.error.is_none()));
    }
}
