// gpui-kit macros refer to `gpui::`, so provide an alias.
extern crate gpui_kit as gpui;

mod github;
mod palette;
mod pending;

use std::{collections::HashMap, sync::Arc, time::Duration};

use github::{Issue, State};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconNamed, Sizable as _, StyledExt as _, Theme,
    button::{Button, ButtonVariants as _},
    input::{Input, InputEvent, InputState},
};
use gpui_kit::{
    Animation, AnimationExt as _, App, AppContext as _, Context, Div, Entity, FocusHandle, Hsla,
    InteractiveElement as _, IntoElement, KeyBinding, ParentElement as _, Render, Role,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    TaskExt as _, TitlebarOptions, Window, WindowBounds, WindowOptions, div,
    prelude::FluentBuilder as _, px, size,
};
use palette::Palette;
use pending::Pending;

/// Label for todos that have not been triaged yet.
const INBOX_LABEL: &str = "inbox";
const PRIORITY_LABEL: &str = "high-priority";

const LIST_CONTEXT: &str = "TodoList";
const ADD_CONTEXT: &str = "AddTodo";

gpui_kit::actions!(
    sumi,
    [
        ToggleDone,
        SelectNext,
        SelectPrevious,
        FocusInput,
        FocusList,
        ShowInbox,
        ShowOpen,
        ShowDone
    ]
);

fn bind_keys(cx: &mut App) {
    let list = Some(LIST_CONTEXT);
    // The input binds these keys itself, so match at its depth to take precedence.
    let input = format!("{ADD_CONTEXT} > Input");
    let input = Some(input.as_str());
    cx.bind_keys([
        KeyBinding::new("j", SelectNext, list),
        KeyBinding::new("down", SelectNext, list),
        KeyBinding::new("k", SelectPrevious, list),
        KeyBinding::new("up", SelectPrevious, list),
        KeyBinding::new("x", ToggleDone, list),
        KeyBinding::new("n", FocusInput, list),
        KeyBinding::new("1", ShowInbox, list),
        KeyBinding::new("2", ShowOpen, list),
        KeyBinding::new("3", ShowDone, list),
        KeyBinding::new("escape", FocusList, input),
        KeyBinding::new("down", FocusList, input),
    ]);
}

struct AppIcon(&'static str);

impl IconNamed for AppIcon {
    fn path(self) -> SharedString {
        self.0.into()
    }
}

const PLUS: &str = "icons/plus.svg";
const CHECK: &str = "icons/check.svg";
const RELOAD: &str = "icons/refresh-cw.svg";

/// How long a completed todo stays in place, showing its seal.
const SEAL_TIME: Duration = Duration::from_millis(650);
/// How long quitting may wait for changes that are still being sent.
const QUIT_TIMEOUT: Duration = Duration::from_secs(10);

type Fetch = Arc<dyn Fn() -> Result<Vec<Issue>, String> + Send + Sync>;
type SetState = Arc<dyn Fn(u64, State) -> Result<(), String> + Send + Sync>;

#[derive(Clone)]
struct Backend {
    fetch: Fetch,
    set_state: SetState,
    pending: Pending,
}

/// A state change made here that a running reload may not know about yet.
struct Change {
    state: State,
    sending: bool,
    /// The seal is showing, and the row has not moved to the done view yet.
    sealing: bool,
}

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    Unsent,
    Todo {
        priority: bool,
    },
    /// Just completed, and about to leave the list.
    Sealed,
    Done,
}

/// One line of the list, in display order.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    /// `None` for todos that exist only in this app.
    number: Option<u64>,
    title: SharedString,
    labels: SharedString,
    priority: bool,
    mark: Mark,
}

impl Row {
    fn issue(issue: &Issue) -> Self {
        let labels = issue
            .labels
            .iter()
            .map(|label| label.name.as_str())
            // These two are shown by the tab and the circle.
            .filter(|name| ![INBOX_LABEL, PRIORITY_LABEL].contains(name))
            .collect::<Vec<_>>();
        let priority = issue.has_label(PRIORITY_LABEL);
        Self {
            number: Some(issue.number),
            title: issue.title.clone().into(),
            labels: labels.join("  ").into(),
            priority: priority && issue.state == State::Open,
            mark: match issue.state {
                State::Closed => Mark::Done,
                State::Open => Mark::Todo { priority },
            },
        }
    }
}

/// Moves an issue to where the fetched order would put it: open issues by creation,
/// closed ones by when they were closed.
fn move_to_state(issues: &mut Vec<Issue>, number: u64, state: State) {
    let Some(index) = issues.iter().position(|issue| issue.number == number) else {
        return;
    };
    if issues[index].state == state {
        return;
    }
    let mut issue = issues.remove(index);
    issue.state = state;
    let index = issues
        .iter()
        .position(|other| other.state == state && (state == State::Closed || other.number < number))
        .unwrap_or(issues.len());
    issues.insert(index, issue);
}

struct Sumi {
    input: Entity<InputState>,
    list_focus: FocusHandle,
    /// Selection and scroll position are kept per view.
    selected: [usize; 3],
    scroll: [ScrollHandle; 3],
    /// Added todos. Sending is not implemented yet, so they live only in memory.
    unsent: Vec<SharedString>,
    /// `None` until the first successful fetch.
    issues: Option<Vec<Issue>>,
    view: View,
    loading: bool,
    error: Option<SharedString>,
    backend: Backend,
    changes: HashMap<u64, Change>,
    _subscriptions: [Subscription; 2],
}

impl Sumi {
    fn new(backend: Backend, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("やることを書く"));
        Theme::sync_system_appearance(Some(window), cx);
        let appearance = cx.observe_window_appearance(window, |_, window, cx| {
            Theme::sync_system_appearance(Some(window), cx);
        });
        let enter = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.add(window, cx);
            }
        });
        input.update(cx, |input, cx| input.focus(window, cx));

        let mut this = Self {
            input,
            list_focus: cx.focus_handle(),
            selected: [0; 3],
            scroll: Default::default(),
            unsent: Vec::new(),
            issues: None,
            view: View::Inbox,
            loading: false,
            error: None,
            backend,
            changes: HashMap::new(),
            _subscriptions: [appearance, enter],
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

        let fetch = self.backend.fetch.clone();
        let result = cx.background_executor().spawn(async move { fetch() });
        cx.spawn(async move |this, cx| {
            let result = result.await;
            this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(issues) => {
                        this.replace_issues(issues);
                        this.error = None;
                    }
                    Err(error) => this.error = Some(error.into()),
                }
                // Later reloads start after these changes reached GitHub.
                this.changes
                    .retain(|_, change| change.sending || change.sealing);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Uses the fetched list, except for changes made here while it was being fetched.
    fn replace_issues(&mut self, mut issues: Vec<Issue>) {
        for (&number, change) in &self.changes {
            let current = self.issues.iter().flatten();
            if !issues.iter().any(|issue| issue.number == number) {
                issues.extend(current.filter(|issue| issue.number == number).cloned());
            }
            if !change.sealing {
                move_to_state(&mut issues, number, change.state);
            }
        }
        self.keeping_selection(|this| this.issues = Some(issues));
    }

    /// Keeps the same issues selected even when their positions change.
    fn keeping_selection(&mut self, change: impl FnOnce(&mut Self)) {
        let selected = View::ALL.map(|view| {
            self.rows(view)
                .get(self.selected[view as usize])
                .and_then(|row| row.number)
        });
        change(self);
        for view in View::ALL {
            let rows = self.rows(view);
            let index = &mut self.selected[view as usize];
            *index = selected[view as usize]
                .and_then(|number| rows.iter().position(|row| row.number == Some(number)))
                .unwrap_or(*index)
                .min(rows.len().saturating_sub(1));
        }
    }

    fn set_issue_state(&mut self, number: u64, state: State) {
        self.keeping_selection(|this| {
            if let Some(issues) = &mut this.issues {
                move_to_state(issues, number, state);
            }
        });
    }

    fn toggle_selected(&mut self, _: &ToggleDone, _: &mut Window, cx: &mut Context<Self>) {
        let rows = self.rows(self.view);
        if let Some(number) = rows
            .get(self.selected[self.view as usize])
            .and_then(|row| row.number)
        {
            self.toggle(number, cx);
        }
    }

    /// Changes the screen first and sends right away. Puts it back if that fails.
    fn toggle(&mut self, number: u64, cx: &mut Context<Self>) {
        if self
            .changes
            .get(&number)
            .is_some_and(|change| change.sending || change.sealing)
        {
            return;
        }
        let Some(issue) = self.issues.iter().flatten().find(|i| i.number == number) else {
            return;
        };
        let title = issue.title.clone();
        let before = issue.state;
        let (state, verb) = match before {
            State::Open => (State::Closed, "完了に"),
            State::Closed => (State::Open, "再開"),
        };
        let sealing = state == State::Closed;
        self.changes.insert(
            number,
            Change {
                state,
                sending: true,
                sealing,
            },
        );
        self.error = None;
        if sealing {
            let timer = cx.background_executor().timer(SEAL_TIME);
            cx.spawn(async move |this, cx| {
                timer.await;
                this.update(cx, |this, cx| this.finish_sealing(number, cx))
                    .ok();
            })
            .detach();
        } else {
            self.set_issue_state(number, state);
        }
        cx.notify();

        let set_state = self.backend.set_state.clone();
        let guard = self.backend.pending.start();
        let result = cx.background_executor().spawn(async move {
            let _guard = guard;
            set_state(number, state)
        });
        cx.spawn(async move |this, cx| {
            let result = result.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(()) => {
                        if let Some(change) = this.changes.get_mut(&number) {
                            change.sending = false;
                        }
                        this.forget_settled(number);
                    }
                    Err(error) => {
                        this.changes.remove(&number);
                        this.set_issue_state(number, before);
                        this.error =
                            Some(format!("「{title}」を{verb}できませんでした。{error}").into());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn finish_sealing(&mut self, number: u64, cx: &mut Context<Self>) {
        // Nothing to do if sending has already failed and the todo was put back.
        let Some(change) = self.changes.get_mut(&number).filter(|c| c.sealing) else {
            return;
        };
        change.sealing = false;
        self.set_issue_state(number, State::Closed);
        self.forget_settled(number);
        cx.notify();
    }

    /// A running reload may have read the old state, so keep the change until it ends.
    fn forget_settled(&mut self, number: u64) {
        let settled = |change: &Change| !change.sending && !change.sealing;
        if !self.loading && self.changes.get(&number).is_some_and(settled) {
            self.changes.remove(&number);
        }
    }

    fn rows(&self, view: View) -> Vec<Row> {
        let mut rows: Vec<_> = self
            .issues_in(view)
            .map(|issue| {
                let mut row = Row::issue(issue);
                let sealing = |change: &Change| change.sealing;
                if self.changes.get(&issue.number).is_some_and(sealing) {
                    row.mark = Mark::Sealed;
                }
                row
            })
            .collect();
        // Stable, so the order from GitHub is kept within each group.
        rows.sort_by_key(|row| !row.priority);
        if view == View::Inbox {
            let unsent = self.unsent.iter().map(|title| Row {
                number: None,
                title: title.clone(),
                labels: SharedString::default(),
                priority: false,
                mark: Mark::Unsent,
            });
            rows.splice(0..0, unsent);
        }
        rows
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        let last = self.rows(self.view).len().saturating_sub(1);
        let index = index.min(last);
        self.selected[self.view as usize] = index;
        self.scroll[self.view as usize].scroll_to_item(index);
        cx.notify();
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        self.select(self.selected[self.view as usize] + 1, cx);
    }

    fn select_previous(&mut self, _: &SelectPrevious, _: &mut Window, cx: &mut Context<Self>) {
        self.select(self.selected[self.view as usize].saturating_sub(1), cx);
    }

    fn focus_input(&mut self, _: &FocusInput, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    fn focus_list(&mut self, _: &FocusList, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.list_focus, cx);
        cx.notify();
    }

    fn show(&mut self, view: View, window: &mut Window, cx: &mut Context<Self>) {
        self.view = view;
        window.focus(&self.list_focus, cx);
        cx.notify();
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
            self.select(0, cx);
            self.input
                .update(cx, |input, cx| input.set_value("", window, cx));
            cx.notify();
        }
    }
}

fn render_mark(mark: Mark, colors: Palette) -> impl IntoElement {
    let shape = div()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(px(18.))
        .mt(px(1.));
    match mark {
        Mark::Unsent => shape
            .rounded_full()
            .border_1()
            .border_dashed()
            .border_color(colors.ring),
        Mark::Todo { priority: false } => shape
            .rounded_full()
            .border(px(1.5))
            .border_color(colors.ring),
        Mark::Todo { priority: true } => shape
            .rounded_full()
            .border_2()
            .border_color(colors.vermilion),
        Mark::Sealed => shape.child(render_seal(colors.vermilion, colors).with_animation(
            "seal",
            Animation::new(Duration::from_millis(160)),
            // Pressed down onto the page: starts large and settles.
            |seal, delta| seal.size(px(26. - 8. * delta)),
        )),
        Mark::Done => shape.child(render_seal(colors.ring, colors).size(px(18.))),
    }
}

/// A square, so that done differs from open in shape as well as in color.
fn render_seal(color: Hsla, colors: Palette) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .bg(color)
        .child(
            Icon::new(AppIcon(CHECK))
                .size(px(13.))
                .text_color(colors.background),
        )
}

fn render_hint(keys: &'static str, label: &'static str, colors: Palette) -> impl IntoElement {
    div()
        .flex()
        .gap_1()
        .child(div().text_color(colors.text).child(keys))
        .child(label)
}

impl Sumi {
    fn render_tab(
        &self,
        view: View,
        colors: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let selected = self.view == view;
        div()
            .id(("tab", view as usize))
            .role(Role::Tab)
            .aria_selected(selected)
            .px_2()
            .py_1()
            .rounded(px(6.))
            .text_size(px(13.))
            .text_color(if selected { colors.text } else { colors.muted })
            .when(selected, |tab| tab.bg(colors.selection))
            .hover(|tab| tab.text_color(colors.text))
            .child(self.tab_label(view))
            .on_click(cx.listener(move |this, _, window, cx| this.show(view, window, cx)))
    }

    fn render_row(
        &self,
        index: usize,
        row: Row,
        selected: bool,
        starts_group: bool,
        colors: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let done = matches!(row.mark, Mark::Done | Mark::Sealed);
        let sealed = row.mark == Mark::Sealed;
        let number = row.number;
        div()
            .id(("row", index))
            .flex()
            .flex_none()
            .items_start()
            .gap(px(10.))
            .px(px(10.))
            .py(px(7.))
            .when(starts_group, |row| row.mt(px(10.)))
            .rounded(px(6.))
            .when(selected, |row| row.bg(colors.selection))
            .child(
                div()
                    .id("mark")
                    .flex_none()
                    .when_some(number, |mark, number| {
                        mark.cursor_pointer()
                            .role(Role::CheckBox)
                            .aria_label(row.title.clone())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                window.focus(&this.list_focus, cx);
                                this.select(index, cx);
                                this.toggle(number, cx);
                            }))
                    })
                    .child(render_mark(row.mark, colors)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    // Only the selected row shows its whole title. `truncate` would also clip
                    // the ellipsis, which can end slightly past the measured width.
                    .when(!selected, |title| title.whitespace_nowrap().text_ellipsis())
                    .when(done, |title| title.text_color(colors.muted))
                    .when(sealed, |title| title.line_through())
                    .child(row.title),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(12.))
                    .text_color(colors.muted)
                    .child(row.labels),
            )
            .when(row.mark == Mark::Unsent, |row| {
                row.child(
                    div()
                        .flex_none()
                        .text_size(px(12.))
                        .text_color(colors.vermilion)
                        .child("未送信"),
                )
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                window.focus(&this.list_focus, cx);
                this.select(index, cx);
            }))
    }
}

impl Render for Sumi {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = Palette::new(cx.theme().is_dark());
        let rows = self.rows(self.view);
        let placeholder = rows.is_empty().then(|| {
            let text = match (&self.issues, self.loading) {
                (Some(_), _) => "ありません",
                (None, true) => "読み込み中…",
                (None, false) => "まだ読み込めていません",
            };
            div().p(px(10.)).text_color(colors.muted).child(text)
        });
        // While typing, no row is selected and every row stays on one line.
        let selected = self
            .list_focus
            .is_focused(window)
            .then_some(self.selected[self.view as usize]);
        let mut after_priority = false;
        let mut elements = Vec::with_capacity(rows.len());
        for (index, row) in rows.into_iter().enumerate() {
            let priority = row.priority;
            let starts_group = after_priority && !priority;
            after_priority = priority;
            elements.push(self.render_row(
                index,
                row,
                selected == Some(index),
                starts_group,
                colors,
                cx,
            ));
        }

        div()
            .v_flex()
            .size_full()
            .bg(colors.background)
            .text_color(colors.text)
            .text_size(px(14.))
            .line_height(px(20.))
            .child(
                div()
                    .key_context(ADD_CONTEXT)
                    .on_action(cx.listener(Self::focus_list))
                    .h_flex()
                    .gap_1()
                    .px(px(20.))
                    .py_1()
                    .border_b_1()
                    .border_color(colors.line)
                    .child(
                        Icon::new(AppIcon(PLUS))
                            .size(px(18.))
                            .text_color(colors.muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.input).appearance(false).large()),
                    ),
            )
            .child(
                div()
                    .h_flex()
                    .gap(px(2.))
                    .px_3()
                    .pt(px(10.))
                    .pb(px(6.))
                    .children(View::ALL.map(|view| self.render_tab(view, colors, cx)))
                    .child(div().flex_1())
                    .child(
                        Button::new("reload")
                            .ghost()
                            .small()
                            .icon(Icon::new(AppIcon(RELOAD)).text_color(colors.muted))
                            .tooltip("再読み込み")
                            .loading(self.loading)
                            .disabled(self.loading)
                            .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                    ),
            )
            .children(self.error.clone().map(|error| {
                div()
                    .px(px(20.))
                    .pb_2()
                    .text_size(px(13.))
                    .text_color(colors.vermilion)
                    .child(error)
            }))
            .child(
                div()
                    .id(self.view.name())
                    .key_context(LIST_CONTEXT)
                    .track_focus(&self.list_focus)
                    .on_action(cx.listener(Self::select_next))
                    .on_action(cx.listener(Self::select_previous))
                    .on_action(cx.listener(Self::toggle_selected))
                    .on_action(cx.listener(Self::focus_input))
                    .on_action(cx.listener(|this, _: &ShowInbox, window, cx| {
                        this.show(View::Inbox, window, cx)
                    }))
                    .on_action(cx.listener(|this, _: &ShowOpen, window, cx| {
                        this.show(View::Open, window, cx)
                    }))
                    .on_action(cx.listener(|this, _: &ShowDone, window, cx| {
                        this.show(View::Done, window, cx)
                    }))
                    .v_flex()
                    .flex_1()
                    .min_h_0()
                    .px(px(10.))
                    .pb_2()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll[self.view as usize])
                    .children(placeholder)
                    .children(elements),
            )
            .child(
                div()
                    .flex()
                    .gap_4()
                    .px(px(20.))
                    .py_2()
                    .border_t_1()
                    .border_color(colors.line)
                    .text_size(px(12.))
                    .text_color(colors.muted)
                    .child(render_hint("j k", "移動", colors))
                    .child(render_hint(
                        "x",
                        if self.view == View::Done {
                            "再開"
                        } else {
                            "完了"
                        },
                        colors,
                    ))
                    .child(render_hint("n", "書く", colors))
                    .child(render_hint("esc", "一覧へ", colors))
                    .child(render_hint("1 2 3", "切替", colors)),
            )
    }
}

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            bind_keys(cx);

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
            let backend = Backend {
                fetch: Arc::new(|| github::fetch_issues(&github::repo_from_env()?)),
                set_state: Arc::new(|number, state| {
                    github::set_state(&github::repo_from_env()?, number, state)
                }),
                pending: Pending::default(),
            };
            // GPUI gives quit handlers only 200 ms, so block here until changes are sent.
            let pending = backend.pending.clone();
            cx.on_app_quit(move |_| {
                pending.wait(QUIT_TIMEOUT);
                async {}
            })
            .detach();
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| Sumi::new(backend, window, cx))
            })
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    use gpui_kit::{TestAppContext, VisualTestContext, component::Root};

    fn open(cx: &mut TestAppContext) -> (Entity<Sumi>, &mut VisualTestContext) {
        open_with(Arc::new(|| Ok(Vec::new())), cx)
    }

    fn open_with(fetch: Fetch, cx: &mut TestAppContext) -> (Entity<Sumi>, &mut VisualTestContext) {
        open_backend(fetch, Arc::new(|_, _| Ok(())), cx)
    }

    fn open_backend(
        fetch: Fetch,
        set_state: SetState,
        cx: &mut TestAppContext,
    ) -> (Entity<Sumi>, &mut VisualTestContext) {
        let backend = Backend {
            fetch,
            set_state,
            pending: Pending::default(),
        };
        cx.update(|cx| {
            gpui_kit::init(cx);
            bind_keys(cx);
        });
        let mut sumi = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| Sumi::new(backend, window, cx));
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

    fn priority_issues() -> Vec<Issue> {
        serde_json::from_str(
            r#"[
                {"number": 3, "title": "a", "state": "open", "labels": [{"name": "dev"}]},
                {"number": 2, "title": "b", "state": "open", "labels": []},
                {"number": 1, "title": "c", "state": "open",
                 "labels": [{"name": "ops"}, {"name": "high-priority"}]}
            ]"#,
        )
        .unwrap()
    }

    fn selected_number(sumi: &Sumi) -> Option<u64> {
        sumi.rows(sumi.view)[sumi.selected[sumi.view as usize]].number
    }

    #[gpui_kit::test]
    fn priority_comes_first_and_is_not_repeated_as_a_label(cx: &mut TestAppContext) {
        let (sumi, cx) = open_with(Arc::new(|| Ok(priority_issues())), cx);
        cx.run_until_parked();

        sumi.read_with(cx, |sumi, _| {
            let rows = sumi.rows(View::Open);
            let numbers: Vec<_> = rows.iter().filter_map(|row| row.number).collect();
            assert_eq!(numbers, [1, 3, 2]);
            assert_eq!(rows[0].labels, "ops");
        });
    }

    #[gpui_kit::test]
    fn keys_move_between_input_list_and_views(cx: &mut TestAppContext) {
        let (sumi, cx) = open_with(Arc::new(|| Ok(priority_issues())), cx);
        cx.run_until_parked();

        // In the input, these are text rather than commands.
        cx.simulate_input("j2");
        cx.simulate_keystrokes("escape 2 j j j k");
        sumi.read_with(cx, |sumi, cx| {
            assert_eq!(sumi.input.read(cx).value(), "j2");
            assert_eq!(sumi.view, View::Open);
            assert_eq!(selected_number(sumi), Some(3));
        });

        // `n` returns to the input without typing itself; `down` leaves it again.
        cx.simulate_keystrokes("n");
        cx.simulate_input("x");
        cx.simulate_keystrokes("down j");
        sumi.read_with(cx, |sumi, cx| {
            assert_eq!(sumi.input.read(cx).value(), "j2x");
            assert_eq!(selected_number(sumi), Some(2));
        });
    }

    #[gpui_kit::test]
    fn reload_keeps_the_same_issue_selected(cx: &mut TestAppContext) {
        let calls = AtomicUsize::new(0);
        let fetch: Fetch = Arc::new(move || {
            let mut issues = priority_issues();
            if calls.fetch_add(1, Ordering::SeqCst) > 0 {
                issues.remove(0);
            }
            Ok(issues)
        });
        let (sumi, cx) = open_with(fetch, cx);
        cx.run_until_parked();

        cx.simulate_keystrokes("escape 2 j j");
        sumi.update(cx, |sumi, cx| sumi.reload(cx));
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| assert_eq!(selected_number(sumi), Some(2)));
    }

    fn numbers(sumi: &Sumi, view: View) -> Vec<u64> {
        sumi.rows(view)
            .iter()
            .filter_map(|row| row.number)
            .collect()
    }

    #[gpui_kit::test]
    fn x_completes_after_the_seal_and_reopens(cx: &mut TestAppContext) {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let log = sent.clone();
        let set_state: SetState = Arc::new(move |number, state| {
            log.lock().unwrap().push((number, state));
            Ok(())
        });
        let (sumi, cx) = open_backend(Arc::new(|| Ok(priority_issues())), set_state, cx);
        cx.run_until_parked();

        // The second `x` falls on a row that is already being completed.
        cx.simulate_keystrokes("escape 2 j x x");
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(sumi.rows(View::Open)[1].mark, Mark::Sealed);
            assert_eq!(numbers(sumi, View::Open), [1, 3, 2]);
        });
        cx.executor().advance_clock(SEAL_TIME);
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(numbers(sumi, View::Open), [1, 2]);
            assert_eq!(numbers(sumi, View::Done), [3]);
            // The next todo takes the selection.
            assert_eq!(selected_number(sumi), Some(2));
            assert!(sumi.changes.is_empty());
        });

        cx.simulate_keystrokes("3 x");
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(numbers(sumi, View::Open), [1, 3, 2])
        });
        assert_eq!(
            *sent.lock().unwrap(),
            [(3, State::Closed), (3, State::Open)]
        );
    }

    #[gpui_kit::test]
    fn failed_completion_puts_the_todo_back(cx: &mut TestAppContext) {
        let (sumi, cx) = open_backend(
            Arc::new(|| Ok(priority_issues())),
            Arc::new(|_, _| Err("失敗".into())),
            cx,
        );
        cx.run_until_parked();

        cx.simulate_keystrokes("escape 2 j x");
        cx.run_until_parked();
        cx.executor().advance_clock(SEAL_TIME);
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(numbers(sumi, View::Open), [1, 3, 2]);
            assert_eq!(
                sumi.rows(View::Open)[1].mark,
                Mark::Todo { priority: false }
            );
            assert!(sumi.error.as_ref().unwrap().contains("失敗"));
            assert!(sumi.changes.is_empty());
        });
    }

    #[gpui_kit::test]
    fn stale_reload_does_not_undo_a_completion(cx: &mut TestAppContext) {
        let (sumi, cx) = open_with(Arc::new(|| Ok(priority_issues())), cx);
        cx.run_until_parked();

        sumi.update(cx, |sumi, cx| {
            // As if a reload had started before the todo was completed.
            sumi.loading = true;
            sumi.toggle(3, cx);
        });
        cx.run_until_parked();
        cx.executor().advance_clock(SEAL_TIME);
        cx.run_until_parked();
        sumi.update(cx, |sumi, _| {
            sumi.replace_issues(priority_issues());
            assert_eq!(numbers(sumi, View::Open), [1, 2]);
            assert_eq!(numbers(sumi, View::Done), [3]);
        });
    }
}
