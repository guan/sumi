// Without this, Windows opens a console window next to the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// gpui-kit macros refer to `gpui::`, so provide an alias.
extern crate gpui_kit as gpui;

rust_i18n::i18n!("locales", fallback = "en");

/// Text in the current language, from `locales/app.yml`.
macro_rules! tr {
    ($($args:tt)*) => {
        rust_i18n::t!($($args)*).into_owned()
    };
}

mod auth;
mod drafts;
mod due;
mod github;
mod guide;
mod language;
mod palette;
mod pending;
mod search;
mod settings;
mod storage;
mod suggest;
mod update;
mod web;

use std::{
    collections::HashMap,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{Duration, SystemTime},
};

use auth::Source;
use drafts::Draft;
use github::{Edit, EditError, Issue, Label, LoadError, Repo, SendError, State};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconNamed, Sizable as _, StyledExt as _,
    WindowExt as _,
    button::{Button, ButtonVariants as _},
    input::{Input, InputEvent, InputState},
};
use gpui_kit::{
    Animation, AnimationExt as _, App, AppContext as _, Context, Div, Entity, FocusHandle,
    Focusable as _, FontWeight, Hsla, InteractiveElement as _, IntoElement, KeyBinding,
    ParentElement as _, Pixels, Render, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TaskExt as _,
    TitlebarOptions, Window, WindowBounds, WindowOptions, div, prelude::FluentBuilder as _, px,
    relative, size,
};
use guide::{Back, CHOOSE_CONTEXT, GUIDE_CONTEXT, Guide, Login, NextRepo, PreviousRepo, Proceed};
use jiff::civil::Date;
use palette::Palette;
use pending::Pending;
use search::{EndSearch, SEARCH_CONTEXT, StartSearch};
use settings::{
    AccountAction, CheckForUpdates, NextSetting, NextValue, OpenSettings, Preferences,
    PreviousSetting, PreviousValue, SETTINGS_CONTEXT, SavePreferences, Setting, dp,
};
use suggest::{AcceptSuggestion, NextSuggestion, PreviousSuggestion, SUGGESTING_CONTEXT};
use update::Release;
use uuid::Uuid;
use web::{OpenPage, PAGE_CONTEXT, Pages, RefreshPage};

/// Label for todos that have not been triaged yet.
const INBOX_LABEL: &str = "inbox";
const PRIORITY_LABEL: &str = "high-priority";

const LIST_CONTEXT: &str = "TodoList";
const ADD_CONTEXT: &str = "AddTodo";
const EDIT_CONTEXT: &str = "EditTitle";

gpui_kit::actions!(
    sumi,
    [
        ToggleDone,
        ToggleInbox,
        TogglePriority,
        EditDue,
        Enter,
        EditSelected,
        CancelEdit,
        OpenInBrowser,
        SelectNext,
        SelectPrevious,
        FocusInput,
        FocusList,
        ShowInbox,
        ShowOpen,
        ShowDone,
        Quit
    ]
);

fn bind_keys(cx: &mut App) {
    let list = Some(LIST_CONTEXT);
    // The input binds these keys itself, so match at its depth to take precedence.
    let input = format!("{ADD_CONTEXT} > Input");
    let input = Some(input.as_str());
    let choosing = format!("{CHOOSE_CONTEXT} > Input");
    let choosing = Some(choosing.as_str());
    let search = format!("{SEARCH_CONTEXT} > Input");
    let search = Some(search.as_str());
    let suggesting = format!("{SUGGESTING_CONTEXT} > Input");
    let suggesting = Some(suggesting.as_str());
    cx.bind_keys([
        KeyBinding::new("j", SelectNext, list),
        KeyBinding::new("down", SelectNext, list),
        KeyBinding::new("k", SelectPrevious, list),
        KeyBinding::new("up", SelectPrevious, list),
        KeyBinding::new("x", ToggleDone, list),
        KeyBinding::new("m", ToggleInbox, list),
        KeyBinding::new("p", TogglePriority, list),
        KeyBinding::new("d", EditDue, list),
        KeyBinding::new("/", StartSearch, list),
        KeyBinding::new("escape", EndSearch, list),
        KeyBinding::new("enter", Enter, list),
        KeyBinding::new("e", EditSelected, list),
        KeyBinding::new("o", OpenInBrowser, list),
        KeyBinding::new("r", RefreshPage, list),
        KeyBinding::new("n", FocusInput, list),
        KeyBinding::new("1", ShowInbox, list),
        KeyBinding::new("2", ShowOpen, list),
        KeyBinding::new("3", ShowDone, list),
        KeyBinding::new("down", NextRepo, choosing),
        KeyBinding::new("up", PreviousRepo, choosing),
        KeyBinding::new("escape", Back, choosing),
        KeyBinding::new(SETTINGS_KEY, OpenSettings, None),
        KeyBinding::new("down", NextSetting, Some(SETTINGS_CONTEXT)),
        KeyBinding::new("j", NextSetting, Some(SETTINGS_CONTEXT)),
        KeyBinding::new("up", PreviousSetting, Some(SETTINGS_CONTEXT)),
        KeyBinding::new("k", PreviousSetting, Some(SETTINGS_CONTEXT)),
        KeyBinding::new("right", NextValue, Some(SETTINGS_CONTEXT)),
        KeyBinding::new("left", PreviousValue, Some(SETTINGS_CONTEXT)),
        KeyBinding::new("enter", Proceed, Some(GUIDE_CONTEXT)),
        KeyBinding::new("escape", Back, Some(GUIDE_CONTEXT)),
        KeyBinding::new("escape", CancelEdit, Some("EditTitle > Input")),
        KeyBinding::new("escape", FocusList, Some(PAGE_CONTEXT)),
        KeyBinding::new(REFRESH_KEY, RefreshPage, Some(PAGE_CONTEXT)),
        KeyBinding::new("escape", FocusList, input),
        KeyBinding::new("down", FocusList, input),
        KeyBinding::new("escape", EndSearch, search),
        KeyBinding::new("enter", FocusList, search),
        KeyBinding::new("down", FocusList, search),
        // After the bindings of the input, so that these win while labels are offered.
        KeyBinding::new("tab", AcceptSuggestion, suggesting),
        KeyBinding::new("enter", AcceptSuggestion, suggesting),
        KeyBinding::new("down", NextSuggestion, suggesting),
        KeyBinding::new("up", PreviousSuggestion, suggesting),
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
/// How old the list may be when the user comes back to the window.
const RELOAD_AFTER: Duration = Duration::from_secs(5 * 60);
/// How long quitting may wait for changes that are still being sent.
const QUIT_TIMEOUT: Duration = Duration::from_secs(10);

const SETTINGS_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-,"
} else {
    "ctrl-,"
};
const REFRESH_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-r"
} else {
    "ctrl-r"
};
const QUIT_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-q"
} else {
    "ctrl-q"
};

type Fetch = Arc<dyn Fn(&str) -> Result<Vec<Issue>, LoadError> + Send + Sync>;
type DirFor = Arc<dyn Fn(&str) -> Option<PathBuf>>;
type Remember = Arc<dyn Fn(&str) -> Result<(), String>>;
type Repos = Arc<dyn Fn() -> Result<(Vec<Repo>, Source), LoadError> + Send + Sync>;
type Apply = Arc<dyn Fn(&str, u64, &Edit) -> Result<(), EditError> + Send + Sync>;
type Create = Arc<dyn Fn(&str, &Draft) -> Result<Issue, SendError> + Send + Sync>;
type LabelNames = Arc<dyn Fn(&str) -> Result<Vec<String>, String> + Send + Sync>;
type CheckUpdate = Arc<dyn Fn() -> Result<Option<Release>, String> + Send + Sync>;
type InstallUpdate = Arc<dyn Fn(&update::Download) -> Result<PathBuf, String> + Send + Sync>;

/// Removes what the account could see: the files here, and all that the web views kept.
type ForgetData = Rc<dyn Fn(Option<Rc<dyn web::Page>>, &mut gpui_kit::App)>;

#[derive(Clone)]
struct Backend {
    fetch: Fetch,
    create: Create,
    repos: Repos,
    /// `None` until one is chosen.
    repo: Option<String>,
    /// Set with `SUMI_REPO`, so it cannot be changed in the app.
    pinned: bool,
    dir_for: DirFor,
    remember: Remember,
    /// Where unsent todos and the cached list are kept. `None` if there is no place for them.
    dir: Option<PathBuf>,
    apply: Apply,
    login: Login,
    pending: Pending,
    open_page: OpenPage,
    labels: LabelNames,
    save_preferences: SavePreferences,
    forget_data: ForgetData,
    check_update: CheckUpdate,
    install_update: InstallUpdate,
}

/// Edits made here that a running reload may not know about yet.
#[derive(Default)]
struct Change {
    state: Option<State>,
    labels: HashMap<String, bool>,
    due: Option<Option<Date>>,
    title: Option<String>,
    /// What was typed as the title, to give it back if it cannot be saved.
    typed: Option<String>,
    sending: bool,
    /// The seal is showing, and the row has not moved to the done view yet.
    sealing: bool,
}

impl Change {
    fn remember(&mut self, edit: &Edit) {
        match edit {
            Edit::State(state) => self.state = Some(*state),
            Edit::Label(name, on) => {
                self.labels.insert(name.clone(), *on);
            }
            Edit::Due(due) => self.due = Some(*due),
            Edit::Title { to, .. } => self.title = Some(to.clone()),
            Edit::All(edits) => edits.iter().for_each(|edit| self.remember(edit)),
        }
    }

    fn forget(&mut self, edit: &Edit) {
        match edit {
            Edit::State(_) => self.state = None,
            Edit::Label(name, _) => {
                self.labels.remove(name);
            }
            Edit::Due(_) => self.due = None,
            Edit::Title { .. } => self.title = None,
            Edit::All(edits) => edits.iter().for_each(|edit| self.forget(edit)),
        }
    }
}

/// Where the keys go, for the hints at the bottom.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    List,
    Page,
    Input,
    Suggesting,
    Search,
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

    fn name(self) -> String {
        match self {
            Self::Inbox => "Inbox".into(),
            Self::Open => "Open".into(),
            Self::Done => tr!("view.done"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    Draft {
        sending: bool,
    },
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
    draft: Option<Uuid>,
    title: SharedString,
    labels: Vec<SharedString>,
    priority: bool,
    due: Option<Date>,
    created: Option<Date>,
    /// Only for done todos.
    closed: Option<Date>,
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
            .map(|name| name.to_string().into())
            .collect();
        let priority = issue.has_label(PRIORITY_LABEL);
        Self {
            number: Some(issue.number),
            draft: None,
            title: issue.title.clone().into(),
            labels,
            priority: priority && issue.state == State::Open,
            due: issue.due().filter(|_| issue.state == State::Open),
            created: issue.created_at.as_deref().and_then(due::local_date),
            closed: issue
                .closed_at
                .as_deref()
                .filter(|_| issue.state == State::Closed)
                .and_then(due::local_date),
            mark: match issue.state {
                State::Closed => Mark::Done,
                State::Open => Mark::Todo { priority },
            },
        }
    }
}

fn apply_edit(issues: &mut Vec<Issue>, number: u64, edit: &Edit) {
    let issue = issues.iter_mut().find(|issue| issue.number == number);
    match edit {
        Edit::State(state) => move_to_state(issues, number, *state),
        Edit::Label(name, on) => {
            if let Some(issue) = issue {
                issue.set_label(name, *on);
            }
        }
        Edit::Title { to, .. } => {
            if let Some(issue) = issue {
                issue.title = to.clone();
            }
        }
        Edit::Due(due) => {
            if let Some(issue) = issue {
                issue.set_due(*due);
            }
        }
        Edit::All(edits) => {
            for edit in edits {
                apply_edit(issues, number, edit);
            }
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

/// The title being edited in place.
struct Editing {
    number: u64,
    /// The title when editing started, or the due date as `due::short` writes it.
    original: String,
    /// The due date is being edited, not the title.
    due: bool,
}

struct Sumi {
    input: Entity<InputState>,
    title_input: Entity<InputState>,
    editing: Option<Editing>,
    list_focus: FocusHandle,
    /// Selection and scroll position are kept per view.
    selected: [usize; 3],
    scroll: [ScrollHandle; 3],
    /// Added todos that have not reached GitHub yet, newest first.
    drafts: Vec<Draft>,
    /// Issues created here that a running reload may not include.
    created: Vec<Issue>,
    /// `None` until the first successful fetch, unless there is a cached list.
    issues: Option<Vec<Issue>>,
    /// Whether the list is still the one from the last run.
    cached: bool,
    view: View,
    loading: bool,
    /// When the list was last read from GitHub.
    loaded_at: Option<SystemTime>,
    error: Option<SharedString>,
    /// A problem found at startup. Unlike `error`, it stays until the app is closed.
    startup_error: Option<SharedString>,
    backend: Backend,
    changes: HashMap<u64, Change>,
    /// Covers the list until it can be read.
    guide: Option<Guide>,
    /// What keeps the list from being read. Set even while a cached list is shown.
    blocked: Option<Guide>,
    guide_focus: FocusHandle,
    repos: Vec<Repo>,
    repos_source: Option<Source>,
    repos_scroll: ScrollHandle,
    repo_input: Entity<InputState>,
    search: Entity<InputState>,
    /// The search is open, even if nothing is typed yet.
    searching: bool,
    /// What is typed in the search, trimmed. Kept here for code that cannot read the input.
    query_cache: String,
    /// Labels in the repository, from GitHub.
    labels: Vec<String>,
    /// The highlighted label among those offered.
    suggestion: usize,
    /// The highlighted row while choosing a repository.
    choice: usize,
    /// Counts repositories opened, to drop what was loaded for an earlier one.
    opened: usize,
    /// The guide was on screen, so the keyboard has to go back to the input.
    guided: bool,
    login_task: Option<Task<()>>,
    pages: Pages,
    preferences: Preferences,
    /// The highlighted row in the settings.
    setting: Setting,
    /// What the settings cover, if not the list.
    before_settings: Option<Guide>,
    /// The highlighted button for the account in the settings.
    account_action: AccountAction,
    /// Logging in to replace the account in use.
    switching: bool,
    /// When Sumi last looked for a new release.
    update_checked: Option<SystemTime>,
    checking_update: bool,
    /// The release offered already, not to offer it again each day.
    offered_update: Option<String>,
    /// The version being downloaded.
    updating: Option<String>,
    _subscriptions: [Subscription; 6],
}

impl Sumi {
    fn new(
        backend: Backend,
        preferences: Preferences,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr!("add.placeholder")));
        settings::apply_look(&preferences, Some(window), cx);
        let appearance = cx.observe_window_appearance(window, |this, window, cx| {
            if this.preferences.appearance.is_none() {
                settings::apply_look(&this.preferences.clone(), Some(window), cx);
            }
        });
        let enter = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => this.add(window, cx),
            InputEvent::Focus => this.commit_title(window, cx),
            InputEvent::Change => {
                this.suggestion = 0;
                cx.notify();
            }
            _ => {}
        });
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr!("search.placeholder")));
        let searched = cx.subscribe(&search, |this, search, event, cx| {
            if matches!(event, InputEvent::Change) {
                let query = search.read(cx).value().trim().to_string();
                this.query_cache = query;
                this.selected[this.view as usize] = 0;
                cx.notify();
            }
        });
        let title_input = cx.new(|cx| InputState::new(window, cx));
        let title_enter = cx.subscribe_in(&title_input, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.commit_title(window, cx);
                // A due date that could not be read stays in the input, to be fixed.
                if this.editing.is_none() {
                    window.focus(&this.list_focus, cx);
                }
            }
        });
        let repo_input = cx.new(|cx| InputState::new(window, cx).placeholder(tr!("choose.filter")));
        let repo_enter =
            cx.subscribe_in(&repo_input, window, |this, _, event, _, cx| match event {
                InputEvent::PressEnter { .. } => this.choose(cx),
                InputEvent::Change => this.highlight(0, cx),
                _ => {}
            });
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.check_again(cx);
                this.reload_if_old(cx);
                this.check_update_if_old(window, cx);
            }
        });
        input.update(cx, |input, cx| input.focus(window, cx));

        let mut this = Self {
            input,
            title_input,
            editing: None,
            list_focus: cx.focus_handle(),
            selected: [0; 3],
            scroll: Default::default(),
            drafts: Vec::new(),
            created: Vec::new(),
            cached: false,
            issues: None,
            view: View::Inbox,
            loading: false,
            loaded_at: None,
            error: None,
            startup_error: None,
            backend,
            changes: HashMap::new(),
            guide: None,
            blocked: None,
            guide_focus: cx.focus_handle(),
            guided: false,
            repos: Vec::new(),
            repos_source: None,
            repos_scroll: ScrollHandle::new(),
            repo_input,
            search,
            searching: false,
            query_cache: String::new(),
            labels: Vec::new(),
            suggestion: 0,
            choice: 0,
            opened: 0,
            login_task: None,
            pages: Pages::default(),
            preferences,
            setting: Setting::default(),
            before_settings: None,
            account_action: AccountAction::default(),
            switching: false,
            update_checked: None,
            checking_update: false,
            offered_update: None,
            updating: None,
            _subscriptions: [
                appearance,
                enter,
                title_enter,
                activation,
                repo_enter,
                searched,
            ],
        };
        this.open_repo();
        if this.preferences.logged_out {
            this.guide = Some(Guide::Start);
            this.blocked = Some(Guide::Start);
        } else {
            this.reload(cx);
        }
        this.check_update(false, window, cx);
        this
    }

    fn check_update_if_old(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let recent = self
            .update_checked
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age < update::CHECK_EVERY);
        if !recent {
            self.check_update(false, window, cx);
        }
    }

    /// Looks for a new release. Unless `asked`, says nothing when there is none or the check fails.
    fn check_update(&mut self, asked: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.checking_update || self.updating.is_some() {
            return;
        }
        self.checking_update = true;
        self.update_checked = Some(SystemTime::now());
        let check = self.backend.check_update.clone();
        let result = cx.background_executor().spawn(async move { check() });
        cx.spawn_in(window, async move |this, cx| {
            let result = result.await;
            this.update_in(cx, |this, window, cx| {
                this.checking_update = false;
                match result {
                    Ok(Some(release)) => {
                        if asked || this.offered_update.as_ref() != Some(&release.version) {
                            this.offer_update(release, window, cx);
                        }
                    }
                    Ok(None) if asked => {
                        let title = tr!("update.latest", version = update::CURRENT);
                        window
                            .open_alert_dialog(cx, move |dialog, _, _| dialog.title(title.clone()));
                    }
                    Err(error) if asked => {
                        let error = tr!("update.check_failed", reason = error);
                        window
                            .open_alert_dialog(cx, move |dialog, _, _| dialog.title(error.clone()));
                    }
                    _ => {}
                }
            })
            .ok();
        })
        .detach();
    }

    fn offer_update(&mut self, release: Release, window: &mut Window, cx: &mut Context<Self>) {
        self.offered_update = Some(release.version.clone());
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let release = release.clone();
            let this = this.clone();
            let installable = release.download.is_some();
            dialog
                .title(tr!("update.title", version = release.version))
                .description(if installable {
                    tr!("update.install", version = update::CURRENT)
                } else {
                    tr!("update.manual", version = update::CURRENT)
                })
                .confirm()
                .ok_text(if installable {
                    tr!("update.restart")
                } else {
                    tr!("update.open_page")
                })
                .cancel_text(tr!("update.later"))
                .on_ok(move |_, _, cx| {
                    match release.download.clone() {
                        Some(download) => {
                            let version = release.version.clone();
                            this.update(cx, |this, cx| this.install_update(version, download, cx))
                                .ok();
                        }
                        None => cx.open_url(&release.page),
                    }
                    true
                })
        });
    }

    /// Downloads the release and opens it in place of this copy.
    fn install_update(
        &mut self,
        version: String,
        download: update::Download,
        cx: &mut Context<Self>,
    ) {
        if self.updating.is_some() {
            return;
        }
        self.updating = Some(version);
        cx.notify();
        let install = self.backend.install_update.clone();
        let result = cx
            .background_executor()
            .spawn(async move { install(&download) });
        cx.spawn(async move |this, cx| {
            let result = result.await;
            this.update(cx, |this, cx| match result {
                Ok(app) => {
                    update::relaunch_on_quit(app);
                    cx.quit();
                }
                Err(error) => {
                    this.updating = None;
                    this.error = Some(tr!("update.failed", reason = error).into());
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Starts over with what is saved here for the current repository.
    fn open_repo(&mut self) {
        let dir = self.backend.dir.as_deref();
        (self.drafts, self.startup_error) = match dir.map(drafts::load) {
            Some(Ok(drafts)) => (drafts, None),
            Some(Err(error)) => (Vec::new(), Some(error.into())),
            None => (Vec::new(), None),
        };
        self.issues = dir.and_then(storage::load_cache);
        self.cached = self.issues.is_some();
        self.pages = Pages::load(dir);
        self.created.clear();
        self.changes.clear();
        self.editing = None;
        self.error = None;
        self.blocked = None;
        self.view = View::Inbox;
        self.selected = [0; 3];
        self.loading = false;
        self.loaded_at = None;
        self.labels.clear();
        self.opened += 1;
    }

    /// Catches up with changes made elsewhere when the user comes back to the window.
    fn reload_if_old(&mut self, cx: &mut Context<Self>) {
        // While a guide is up or the login has a problem, `check_again` decides. Reading the login
        // again could make macOS ask for permission each time.
        if self.guide.is_some() || self.blocked.is_some() || self.preferences.logged_out {
            return;
        }
        // Unlike `Instant`, this goes on while the computer sleeps. A clock that was set back
        // gives an error, which counts as old.
        let recent = self
            .loaded_at
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age < RELOAD_AFTER);
        if !recent {
            self.reload(cx);
        }
    }

    /// Refetches the list in the background. On failure, keeps the current list and shows the error.
    fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = self.backend.repo.clone() else {
            return self.load_repos(cx);
        };
        if self.loading {
            return;
        }
        self.loading = true;
        cx.notify();

        let opened = self.opened;
        let fetch = self.backend.fetch.clone();
        let result = cx.background_executor().spawn(async move { fetch(&repo) });
        cx.spawn(async move |this, cx| {
            let result = result.await;
            this.update(cx, |this, cx| {
                if this.opened != opened {
                    return;
                }
                this.loading = false;
                match result {
                    Ok(issues) => {
                        // Choosing another repository goes on undisturbed.
                        if !matches!(this.guide, Some(Guide::Choose | Guide::Settings)) {
                            this.guide = None;
                        }
                        this.blocked = None;
                        this.error = None;
                        this.replace_issues(issues, cx);
                        this.created.clear();
                        this.cached = false;
                        this.save_cache();
                        this.loaded_at = Some(SystemTime::now());
                        this.pages.check = true;
                        this.load_labels(cx);
                    }
                    Err(error) => this.cannot_load(error),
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

    /// Failures only mean fewer labels to offer.
    fn load_labels(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = self.backend.repo.clone() else {
            return;
        };
        let (opened, labels) = (self.opened, self.backend.labels.clone());
        let result = cx.background_executor().spawn(async move { labels(&repo) });
        cx.spawn(async move |this, cx| {
            let result = result.await;
            this.update(cx, |this, _| {
                if let (Ok(labels), true) = (result, this.opened == opened) {
                    this.labels = labels;
                }
            })
            .ok();
        })
        .detach();
    }

    /// Says why nothing could be loaded, in the guide or above the cached list.
    fn cannot_load(&mut self, error: LoadError) {
        let mut message = match error {
            LoadError::SignedOut { refused } => {
                self.block(Guide::Start);
                if refused {
                    tr!("error.login_expired")
                } else if self.guide.is_some() {
                    // The guide says so itself.
                    String::new()
                } else {
                    tr!("error.signed_out")
                }
            }
            LoadError::NoAccess(source) => {
                self.block(Guide::NoAccess(source));
                if self.guide.is_some() {
                    String::new()
                } else {
                    tr!("error.no_access")
                }
            }
            LoadError::Locked => {
                self.block(Guide::Locked);
                if self.guide.is_some() {
                    String::new()
                } else {
                    tr!("error.login_unreadable")
                }
            }
            LoadError::Failed(error) => {
                // Logged in, so the list can show what went wrong.
                if self.guide == Some(Guide::Checking) {
                    self.guide = None;
                }
                self.blocked = None;
                error
            }
        };
        if self.logging_in() {
            return;
        }
        if self.cached && self.guide.is_none() {
            message.push_str(&tr!("error.showing_cache"));
        }
        self.error = (!message.is_empty()).then(|| message.into());
    }

    /// Uses the fetched list, except for changes made here while it was being fetched.
    fn replace_issues(&mut self, mut issues: Vec<Issue>, cx: &mut Context<Self>) {
        for issue in &self.created {
            if !issues.iter().any(|other| other.number == issue.number) {
                issues.insert(0, issue.clone());
            }
        }
        // Sent after all, even though the response never arrived.
        let arrived = |draft: &Draft| {
            !draft.sending && draft.maybe_sent && issues.iter().any(|issue| issue.is_from(draft))
        };
        let remaining: Vec<_> = self
            .drafts
            .iter()
            .filter(|d| !arrived(d))
            .cloned()
            .collect();
        let drafts_changed = remaining.len() != self.drafts.len();
        for (&number, change) in &self.changes {
            let current = self.issues.iter().flatten();
            if !issues.iter().any(|issue| issue.number == number) {
                issues.extend(current.filter(|issue| issue.number == number).cloned());
            }
            for (name, on) in &change.labels {
                apply_edit(&mut issues, number, &Edit::Label(name.clone(), *on));
            }
            if let Some(due) = change.due {
                apply_edit(&mut issues, number, &Edit::Due(due));
            }
            if let Some(to) = change.title.clone() {
                let from = String::new();
                apply_edit(&mut issues, number, &Edit::Title { from, to });
            }
            if let Some(state) = change.state
                && !change.sealing
            {
                apply_edit(&mut issues, number, &Edit::State(state));
            }
        }
        self.keeping_selection(|this| {
            this.drafts = remaining;
            this.issues = Some(issues);
        });
        self.drop_hidden_edit(cx);
        if drafts_changed {
            self.save_drafts();
        }
    }

    /// Ends editing if the todo has left this view. Shows what was typed, so it can be copied.
    fn drop_hidden_edit(&mut self, cx: &mut Context<Self>) {
        let Some(editing) = &self.editing else {
            return;
        };
        let number = Some(editing.number);
        if !self.rows(self.view).iter().any(|row| row.number == number) {
            let text = self.title_input.read(cx).value();
            self.error = Some(tr!("error.edit_dropped", text = text).into());
            self.editing = None;
            cx.notify();
        }
    }

    fn save_cache(&self) {
        if let (Some(dir), Some(issues)) = (&self.backend.dir, &self.issues) {
            storage::save_cache(dir, issues);
        }
    }

    /// Keeps the same issues selected even when their positions change.
    fn keeping_selection(&mut self, change: impl FnOnce(&mut Self)) {
        let selected = View::ALL.map(|view| {
            self.rows(view)
                .get(self.selected[view as usize])
                .map(|row| (row.number, row.draft))
        });
        change(self);
        for view in View::ALL {
            let rows = self.rows(view);
            let index = &mut self.selected[view as usize];
            *index = selected[view as usize]
                .and_then(|key| rows.iter().position(|row| (row.number, row.draft) == key))
                .unwrap_or(*index)
                .min(rows.len().saturating_sub(1));
        }
    }

    fn edit_issue(&mut self, number: u64, edit: &Edit) {
        self.keeping_selection(|this| {
            if let Some(issues) = &mut this.issues {
                apply_edit(issues, number, edit);
            }
        });
    }

    fn selected_issue(&self) -> Option<&Issue> {
        let rows = self.rows(self.view);
        let number = rows.get(self.selected[self.view as usize])?.number?;
        self.issues.iter().flatten().find(|i| i.number == number)
    }

    fn toggle_done_selected(
        &mut self,
        _: &ToggleDone,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(number) = self.selected_issue().map(|issue| issue.number) {
            self.toggle_done(number, window, cx);
        }
    }

    fn toggle_done(&mut self, number: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(issue) = self.issues.iter().flatten().find(|i| i.number == number) else {
            return;
        };
        let (state, name) = match issue.state {
            State::Open => (State::Closed, "error.complete"),
            State::Closed => (State::Open, "error.reopen"),
        };
        let undo = Edit::State(issue.state);
        self.apply(number, Edit::State(state), undo, name, window, cx);
    }

    /// Moves a todo between the inbox and the open view.
    fn toggle_inbox_selected(
        &mut self,
        _: &ToggleInbox,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(issue) = self.selected_issue().filter(|i| i.state == State::Open) else {
            return;
        };
        let inbox = issue.has_label(INBOX_LABEL);
        let name = if inbox {
            "error.to_open"
        } else {
            "error.to_inbox"
        };
        let number = issue.number;
        self.apply(
            number,
            Edit::Label(INBOX_LABEL.into(), !inbox),
            Edit::Label(INBOX_LABEL.into(), inbox),
            name,
            window,
            cx,
        );
    }

    fn toggle_priority_selected(
        &mut self,
        _: &TogglePriority,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(issue) = self.selected_issue().filter(|i| i.state == State::Open) else {
            return;
        };
        let on = issue.has_label(PRIORITY_LABEL);
        let name = if on {
            "error.unprioritize"
        } else {
            "error.prioritize"
        };
        let number = issue.number;
        self.apply(
            number,
            Edit::Label(PRIORITY_LABEL.into(), !on),
            Edit::Label(PRIORITY_LABEL.into(), on),
            name,
            window,
            cx,
        );
    }

    /// Changes the screen first and sends right away. Puts it back with `undo` if that fails.
    fn apply(
        &mut self,
        number: u64,
        edit: Edit,
        undo: Edit,
        failure: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(issue) = self.issues.iter().flatten().find(|i| i.number == number) else {
            return;
        };
        let title = issue.title.clone();
        let change = self.changes.entry(number).or_default();
        if change.sending || change.sealing {
            return;
        }
        change.sending = true;
        change.remember(&edit);
        self.error = None;
        if edit == Edit::State(State::Closed) {
            change.sealing = true;
            let timer = cx.background_executor().timer(SEAL_TIME);
            cx.spawn(async move |this, cx| {
                timer.await;
                this.update(cx, |this, cx| this.finish_sealing(number, cx))
                    .ok();
            })
            .detach();
        } else {
            self.edit_issue(number, &edit);
        }
        cx.notify();

        let apply = self.backend.apply.clone();
        let repo = self.backend.repo.clone().unwrap_or_default();
        let guard = self.backend.pending.start();
        let result = cx.background_executor().spawn(async move {
            let _guard = guard;
            (apply(&repo, number, &edit), edit)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (result, edit) = result.await;
            this.update_in(cx, |this, window, cx| {
                let mut typed = None;
                if let Some(change) = this.changes.get_mut(&number) {
                    change.sending = false;
                    typed = change.typed.take();
                    if result.is_err() {
                        change.sealing = false;
                        change.forget(&edit);
                    }
                }
                let sent = result.is_ok();
                match result {
                    Ok(()) => {}
                    Err(EditError::Failed(error)) => {
                        this.edit_issue(number, &undo);
                        this.error = Some(tr!(failure, title = title, error = error).into());
                        if let Some(typed) = typed {
                            this.reopen_title(number, typed, window, cx);
                        }
                    }
                    Err(EditError::TitleChanged(latest)) => {
                        this.edit_issue(number, &undo);
                        let latest_title = Edit::Title {
                            from: String::new(),
                            to: latest.clone(),
                        };
                        this.edit_issue(number, &latest_title);
                        let typed = typed.unwrap_or_default();
                        this.error =
                            Some(tr!("error.title_changed", latest = latest, to = typed).into());
                        this.reopen_title(number, typed, window, cx);
                    }
                }
                if sent {
                    this.page_outdated(number, window, cx);
                }
                this.save_cache();
                this.forget_settled(number);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn edit_selected(&mut self, _: &EditSelected, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_draft().is_some() {
            return self.rewrite_selected(window, cx);
        }
        let Some(issue) = self.selected_issue() else {
            return;
        };
        let busy = |change: &Change| change.sending || change.sealing;
        if !self.changes.get(&issue.number).is_some_and(busy) {
            let title = issue.title.clone();
            self.edit_title(issue.number, title.clone(), title, window, cx);
        }
    }

    fn edit_title(
        &mut self,
        number: u64,
        original: String,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editing = Some(Editing {
            number,
            original,
            due: false,
        });
        self.title_input.update(cx, |input, cx| {
            input.set_placeholder("", window, cx);
        });
        self.title_input.update(cx, |input, cx| {
            let end = text.len();
            input.set_value(text, window, cx);
            input.set_selected_range(end..end, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    /// Gives back what was typed, unless the user has moved on to something else.
    fn edit_due_selected(&mut self, _: &EditDue, window: &mut Window, cx: &mut Context<Self>) {
        let Some(issue) = self.selected_issue().filter(|i| i.state == State::Open) else {
            return;
        };
        let busy = |change: &Change| change.sending || change.sealing;
        if self.changes.get(&issue.number).is_some_and(busy) {
            return;
        }
        let number = issue.number;
        let text = issue
            .due()
            .map(|due| due::short(due, due::today()))
            .unwrap_or_default();
        self.editing = Some(Editing {
            number,
            original: text.clone(),
            due: true,
        });
        self.title_input.update(cx, |input, cx| {
            input.set_placeholder(tr!("due.placeholder"), window, cx);
            let end = text.len();
            input.set_value(text, window, cx);
            input.set_selected_range(0..end, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    /// Sends the due date being edited. A blank one clears it; one that cannot be read is kept
    /// in the input, to be fixed.
    fn commit_due(
        &mut self,
        number: u64,
        original: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.title_input.read(cx).value().trim().to_string();
        if text == original {
            return;
        }
        let today = due::today();
        let to = if text.is_empty() {
            None
        } else {
            match due::parse(text.trim_start_matches(due::MARK), today) {
                Some(due) => Some(due),
                None => {
                    self.error = Some(tr!("error.bad_due", text = text).into());
                    self.editing = Some(Editing {
                        number,
                        original,
                        due: true,
                    });
                    return;
                }
            }
        };
        let Some(issue) = self.issues.iter().flatten().find(|i| i.number == number) else {
            return;
        };
        let from = issue.due();
        if from != to {
            self.apply(
                number,
                Edit::Due(to),
                Edit::Due(from),
                "error.set_due",
                window,
                cx,
            );
        }
    }

    fn reopen_title(
        &mut self,
        number: u64,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let issue = self.selected_issue().filter(|i| i.number == number);
        if let Some(original) = issue.map(|issue| issue.title.clone())
            && self.list_focus.is_focused(window)
        {
            self.edit_title(number, original, text, window, cx);
        }
    }

    /// Saves the title being edited. Blank or unchanged titles are not sent. `#label` and `@date`
    /// words become labels and the due date, like when adding a todo.
    fn commit_title(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Editing {
            number,
            original,
            due,
        }) = self.editing.take()
        else {
            return;
        };
        cx.notify();
        if due {
            return self.commit_due(number, original, window, cx);
        }
        let typed = self.title_input.read(cx).value().trim().to_string();
        if typed.is_empty() || typed == original {
            return;
        }
        let Some(issue) = self.issues.iter().flatten().find(|i| i.number == number) else {
            return;
        };
        let known: Vec<_> = self
            .known_labels()
            .into_iter()
            .map(|name| Label { name })
            .collect();
        let (text, due) = due::split(&typed, due::today());
        let (mut to, labels) = github::split_labels(&text, &known);
        if to.is_empty() {
            // Only a due date was typed.
            to = original.clone();
        }

        // The title goes first, since nothing is sent if it was changed elsewhere.
        let (mut edits, mut undos) = (Vec::new(), Vec::new());
        if to != original {
            undos.push(Edit::Title {
                from: to.clone(),
                to: original.clone(),
            });
            edits.push(Edit::Title { from: original, to });
        }
        for name in labels {
            if !issue.has_label(&name) {
                undos.push(Edit::Label(name.clone(), false));
                edits.push(Edit::Label(name, true));
            }
        }
        if due.is_some() && due != issue.due() {
            undos.push(Edit::Due(issue.due()));
            edits.push(Edit::Due(due));
        }
        if edits.is_empty() {
            return;
        }
        let (edit, undo) = (Edit::All(edits), Edit::All(undos));
        self.apply(number, edit, undo, "error.rename", window, cx);
        if let Some(change) = self.changes.get_mut(&number) {
            change.typed = Some(typed);
        }
    }

    fn cancel_title(&mut self, _: &CancelEdit, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = None;
        self.error = None;
        window.focus(&self.list_focus, cx);
        cx.notify();
    }

    fn open_selected(&mut self, _: &OpenInBrowser, _: &mut Window, cx: &mut Context<Self>) {
        if let (Some(repo), Some(issue)) = (&self.backend.repo, self.selected_issue()) {
            cx.open_url(&github::issue_url(repo, issue.number));
        }
    }

    fn finish_sealing(&mut self, number: u64, cx: &mut Context<Self>) {
        // Nothing to do if sending has already failed and the todo was put back.
        let Some(change) = self.changes.get_mut(&number).filter(|c| c.sealing) else {
            return;
        };
        change.sealing = false;
        self.edit_issue(number, &Edit::State(State::Closed));
        self.save_cache();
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

    /// The rows of a view, as narrowed by the search.
    fn rows(&self, view: View) -> Vec<Row> {
        let mut rows = self.all_rows(view);
        if !self.query_cache.is_empty() {
            rows.retain(|row| search::matches(row, &self.query_cache));
        }
        rows
    }

    fn all_rows(&self, view: View) -> Vec<Row> {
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
        // Stable, so the order from GitHub is kept among todos without a due date.
        rows.sort_by_key(|row| (!row.priority, row.due.is_none(), row.due));
        if view == View::Inbox {
            let drafts = self.drafts.iter().map(|draft| Row {
                number: None,
                draft: Some(draft.id),
                title: draft.text.clone().into(),
                labels: Vec::new(),
                priority: false,
                due: draft.due,
                created: None,
                closed: None,
                mark: Mark::Draft {
                    sending: draft.sending,
                },
            });
            rows.splice(0..0, drafts);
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
        self.commit_title(window, cx);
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
            view.name()
        } else {
            format!("{} {}", view.name(), self.issues_in(view).count())
        }
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().trim().to_string();
        let (text, due) = due::split(&text, due::today());
        if text.is_empty() {
            return;
        }
        let draft = Draft::new(text, due);
        let id = draft.id;
        self.drafts.insert(0, draft);
        // Make the added todo visible.
        self.view = View::Inbox;
        self.select(0, cx);
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.send(id, cx);
    }

    fn send(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let Some(draft) = self.drafts.iter_mut().find(|d| d.id == id && !d.sending) else {
            return;
        };
        let request = draft.clone();
        draft.sending = true;
        // Saved before sending, in case the app dies before the result is known.
        draft.maybe_sent = true;
        self.error = None;
        self.save_drafts();
        cx.notify();

        let create = self.backend.create.clone();
        let repo = self.backend.repo.clone().unwrap_or_default();
        let guard = self.backend.pending.start();
        let result = cx.background_executor().spawn(async move {
            let _guard = guard;
            create(&repo, &request)
        });
        cx.spawn(async move |this, cx| {
            let result = result.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(issue) => this.finish_sending(id, issue, cx),
                    Err(error) => {
                        if let Some(draft) = this.drafts.iter_mut().find(|d| d.id == id) {
                            draft.sending = false;
                            draft.maybe_sent = error.maybe_sent;
                            this.error = Some(
                                tr!("error.unsent", title = draft.text, error = error.message)
                                    .into(),
                            );
                        }
                        this.save_drafts();
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Replaces the draft with the issue created from it.
    fn finish_sending(&mut self, id: Uuid, issue: Issue, cx: &mut Context<Self>) {
        let number = issue.number;
        let inbox = View::Inbox as usize;
        let was_selected = self
            .rows(View::Inbox)
            .get(self.selected[inbox])
            .is_some_and(|row| row.draft == Some(id));
        self.keeping_selection(|this| {
            this.drafts.retain(|draft| draft.id != id);
            if this.loading || this.issues.is_none() {
                this.created.push(issue.clone());
            }
            if let Some(issues) = &mut this.issues
                && !issues.iter().any(|other| other.number == number)
            {
                issues.insert(0, issue);
            }
        });
        if was_selected {
            let rows = self.rows(View::Inbox);
            if let Some(index) = rows.iter().position(|row| row.number == Some(number)) {
                self.selected[inbox] = index;
            }
        }
        self.save_drafts();
        self.save_cache();
        if self.issues.is_none() {
            self.reload(cx);
        }
    }

    fn save_drafts(&mut self) {
        let saved = self
            .backend
            .dir
            .as_deref()
            .is_some_and(|dir| drafts::save(dir, &self.drafts).is_ok());
        if !saved && !self.drafts.is_empty() {
            self.error = Some(tr!("error.drafts_unsaved").into());
        }
    }

    fn selected_draft(&self) -> Option<&Draft> {
        let rows = self.rows(self.view);
        let id = rows.get(self.selected[self.view as usize])?.draft?;
        self.drafts.iter().find(|draft| draft.id == id)
    }

    /// Sends an unsent todo again, or moves into the page of any other.
    fn enter_selected(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.selected_draft().map(|draft| draft.id) {
            self.send(id, cx);
        } else if Self::has_room_for_page(window) {
            self.enter_page(window, cx);
        }
    }

    /// Moves an unsent todo back into the input, to change it or to drop it.
    fn rewrite_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.selected_draft().filter(|draft| !draft.sending) else {
            return;
        };
        let (id, text) = (draft.id, draft.text.clone());
        if draft.maybe_sent {
            self.error = Some(tr!("error.maybe_sent").into());
        } else if !self.input.read(cx).value().is_empty() {
            self.error = Some(tr!("error.input_in_use").into());
        } else {
            self.keeping_selection(|this| this.drafts.retain(|draft| draft.id != id));
            self.error = None;
            self.save_drafts();
            self.input.update(cx, |input, cx| {
                input.set_value(text, window, cx);
                input.focus(window, cx);
            });
        }
        cx.notify();
    }
}

/// Of the card that holds the rows.
const CARD_RADIUS: Pixels = px(8.);

fn render_mark(mark: Mark, colors: Palette) -> impl IntoElement {
    let shape = div()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(dp(18.))
        .mt(dp(1.));
    match mark {
        Mark::Draft { .. } => shape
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
            |seal, delta| seal.size(dp(26. - 8. * delta)),
        )),
        Mark::Done => shape.child(render_seal(colors.ring, colors).size(dp(18.))),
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
                .size(dp(13.))
                .text_color(colors.background),
        )
}

fn render_hint(keys: &'static str, label: String, colors: Palette) -> impl IntoElement {
    div()
        .flex()
        .gap_1()
        .child(div().text_color(colors.text).child(keys))
        .child(label)
}

impl Sumi {
    /// The keys that work right now.
    fn hints(&self, focus: Focus, wide: bool) -> Vec<(&'static str, String)> {
        let (in_list, in_page) = (focus == Focus::List, focus == Focus::Page);
        if self.editing.is_some() {
            let mut hints = vec![("enter", tr!("hint.save")), ("esc", tr!("hint.cancel"))];
            if self.editing.as_ref().is_some_and(|editing| editing.due) {
                hints.push(("", tr!("hint.due_examples")));
            }
            return hints;
        }
        if in_page {
            return vec![("esc", tr!("hint.to_list"))];
        }
        match focus {
            Focus::Suggesting => {
                return vec![("tab", tr!("hint.use_label")), ("↑ ↓", tr!("hint.move"))];
            }
            Focus::Search => {
                return vec![
                    ("enter", tr!("hint.to_list")),
                    ("esc", tr!("hint.end_search")),
                ];
            }
            _ => {}
        }
        if !in_list {
            return vec![("enter", tr!("hint.add")), ("esc", tr!("hint.to_list"))];
        }
        let mut hints = vec![("j k", tr!("hint.move"))];
        if self.selected_draft().is_some() {
            hints.extend([("enter", tr!("hint.resend")), ("e", tr!("hint.rewrite"))]);
        } else {
            match self.view {
                View::Inbox => {
                    hints.extend([("x", tr!("hint.done")), ("m", tr!("hint.to_open"))]);
                    hints.extend([("p", self.priority_hint()), ("d", tr!("hint.due"))]);
                }
                View::Open => {
                    hints.extend([("x", tr!("hint.done")), ("m", tr!("hint.to_inbox"))]);
                    hints.extend([("p", self.priority_hint()), ("d", tr!("hint.due"))]);
                }
                View::Done => hints.push(("x", tr!("hint.reopen"))),
            }
            hints.extend([("e", tr!("hint.edit")), ("o", tr!("hint.open"))]);
            if wide {
                hints.extend([
                    ("enter", tr!("hint.to_page")),
                    ("r", tr!("hint.refresh_page")),
                ]);
            }
        }
        hints.push(("n", tr!("hint.write")));
        if self.searching || !self.query_cache.is_empty() {
            hints.push(("esc", tr!("hint.end_search")));
        } else {
            hints.push(("/", tr!("hint.search")));
        }
        hints.push(("1 2 3", tr!("hint.switch")));
        hints
    }

    fn priority_hint(&self) -> String {
        if self
            .selected_issue()
            .is_some_and(|issue| issue.has_label(PRIORITY_LABEL))
        {
            tr!("hint.unprioritize")
        } else {
            tr!("hint.prioritize")
        }
    }

    fn is_editing(&self, number: Option<u64>) -> bool {
        self.editing
            .as_ref()
            .is_some_and(|editing| Some(editing.number) == number)
    }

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
            .text_size(dp(13.))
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
        last: bool,
        colors: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let done = matches!(row.mark, Mark::Done | Mark::Sealed);
        let sealed = row.mark == Mark::Sealed;
        let number = row.number;
        let editing_due = self.is_editing(number) && self.editing.as_ref().is_some_and(|e| e.due);
        let editing = self.is_editing(number) && !editing_due;
        let mono = cx.theme().mono_font_family.clone();
        let today = due::today();
        let date = match (row.closed, row.created) {
            (Some(closed), _) => Some(due::closed(closed, today)),
            (None, Some(created)) => Some(due::created(created, today)),
            (None, None) => None,
        };
        // A due date says more about when to act than the age does.
        let badge = if let Some(due) = row.due {
            let (text, overdue) = due::describe(due, today);
            let color = if overdue {
                colors.vermilion
            } else {
                colors.text
            };
            Some((tr!("list.due", date = text), color, colors.selection))
        } else {
            row.created
                .filter(|_| !done)
                .and_then(|created| due::age(created, today))
                .map(|(text, old)| {
                    if old {
                        (text, colors.amber, colors.amber_background)
                    } else {
                        (text, colors.muted, colors.selection)
                    }
                })
        };
        let unsent = row
            .draft
            .filter(|_| row.mark == Mark::Draft { sending: false });
        div()
            .id(("row", index))
            .flex()
            .flex_none()
            .items_start()
            .gap(dp(10.))
            .px(dp(12.))
            .py(dp(10.))
            .when(!last, |row| row.border_b_1().border_color(colors.line))
            // The card does not clip its corners.
            .when(index == 0, |row| row.rounded_t(CARD_RADIUS))
            .when(last, |row| row.rounded_b(CARD_RADIUS))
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
                                this.commit_title(window, cx);
                                window.focus(&this.list_focus, cx);
                                this.select(index, cx);
                                this.toggle_done(number, window, cx);
                            }))
                    })
                    .child(render_mark(row.mark, colors)),
            )
            .child(
                div()
                    .flex_none()
                    .min_w(dp(34.))
                    .font_family(mono.clone())
                    .text_size(dp(12.))
                    .text_color(colors.muted)
                    .children(number.map(|number| format!("#{number}"))),
            )
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(dp(3.))
                    .when(editing, |column| {
                        column.child(
                            div()
                                .key_context(EDIT_CONTEXT)
                                .on_action(cx.listener(Self::cancel_title))
                                // The input is taller than a line. Centering it in one keeps the
                                // row from moving when editing starts.
                                .h(dp(20.))
                                .flex()
                                .items_center()
                                .child(Input::new(&self.title_input).appearance(false).p_0()),
                        )
                    })
                    .when(!editing, |column| {
                        column.child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .when(done, |title| title.text_color(colors.muted))
                                .when(sealed, |title| title.line_through())
                                .child(row.title.clone()),
                        )
                    })
                    .when(date.is_some() || !row.labels.is_empty(), |column| {
                        column.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_x(dp(8.))
                                .gap_y(dp(4.))
                                .text_size(dp(12.))
                                .text_color(colors.muted)
                                .children(date.map(|date| div().font_family(mono).child(date)))
                                .children(row.labels.into_iter().map(|label| {
                                    div()
                                        .px(dp(7.))
                                        .rounded_full()
                                        .border_1()
                                        .border_color(colors.line)
                                        .bg(colors.background)
                                        .child(label)
                                })),
                        )
                    }),
            )
            .when(editing_due, |row| {
                row.child(
                    div()
                        .key_context(EDIT_CONTEXT)
                        .on_action(cx.listener(Self::cancel_title))
                        .flex_none()
                        .w(dp(150.))
                        .h(dp(20.))
                        .flex()
                        .items_center()
                        .text_size(dp(12.))
                        .child(Input::new(&self.title_input).appearance(false).p_0()),
                )
            })
            .when_some(
                badge.filter(|_| !editing_due),
                |row, (text, color, background)| {
                    row.child(
                        div()
                            .flex_none()
                            .px(dp(8.))
                            .rounded_full()
                            // Still visible as a shape on the selected row.
                            .bg(if selected && background == colors.selection {
                                colors.card
                            } else {
                                background
                            })
                            .text_size(dp(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color)
                            .child(text),
                    )
                },
            )
            .when_some(unsent, |row, id| {
                row.child(
                    div()
                        .id("resend")
                        .role(Role::Button)
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            window.focus(&this.list_focus, cx);
                            this.select(index, cx);
                            this.send(id, cx);
                        }))
                        .flex_none()
                        .text_size(dp(12.))
                        .text_color(colors.vermilion)
                        .child(tr!("list.unsent")),
                )
            })
            .when(!editing, |row| {
                row.on_click(cx.listener(move |this, _, window, cx| {
                    this.commit_title(window, cx);
                    window.focus(&this.list_focus, cx);
                    this.select(index, cx);
                }))
            })
    }
}

impl Render for Sumi {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = Palette::new(cx.theme().is_dark());
        if let Some(guide) = self.guide.clone() {
            let typing = self.repo_input.focus_handle(cx);
            if !self.guide_focus.contains_focused(window, cx) {
                window.focus(&self.guide_focus, cx);
            }
            if guide == Guide::Choose && self.guide_focus.is_focused(window) {
                window.focus(&typing, cx);
            } else if guide != Guide::Choose && typing.is_focused(window) {
                window.focus(&self.guide_focus, cx);
            }
            self.guided = true;
            self.pages.hide();
            return self.render_guide(&guide, colors, cx).into_any_element();
        }
        if std::mem::take(&mut self.guided) {
            self.input.update(cx, |input, cx| input.focus(window, cx));
        }
        // The title input is gone once editing ends, so it must not keep the keyboard.
        if self.editing.is_none() && self.title_input.focus_handle(cx).is_focused(window) {
            window.focus(&self.list_focus, cx);
        }
        let rows = self.rows(self.view);
        let placeholder = rows.is_empty().then(|| {
            let text = match (&self.issues, self.loading) {
                (Some(_), _) if !self.query_cache.is_empty() => tr!("list.no_match"),
                (Some(_), _) => tr!("list.empty"),
                (None, true) => tr!("list.loading"),
                (None, false) => tr!("list.unavailable"),
            };
            div().p(dp(10.)).text_color(colors.muted).child(text)
        });
        let typing = self.input.focus_handle(cx).is_focused(window);
        let suggestions = if typing {
            self.suggestions(cx)
        } else {
            Vec::new()
        };
        let wide = Self::has_room_for_page(window);
        if wide {
            if self.list_focus.is_focused(window) {
                self.follow_selection(window, cx);
            }
            if std::mem::take(&mut self.pages.check) {
                self.update_shown_page(window, cx);
                self.start_prefetch(window, cx);
            }
        } else {
            if self.pages.is_focused(window, cx) {
                window.focus(&self.list_focus, cx);
            }
            self.pages.hide();
        }
        let in_page = self.pages.is_focused(window, cx);
        // While typing, no row is selected.
        let selected = (in_page || self.list_focus.is_focused(window))
            .then_some(self.selected[self.view as usize]);
        let focus = if in_page {
            Focus::Page
        } else if selected.is_some() {
            Focus::List
        } else if !suggestions.is_empty() {
            Focus::Suggesting
        } else if self.search.focus_handle(cx).is_focused(window) {
            Focus::Search
        } else {
            Focus::Input
        };
        let last = rows.len().saturating_sub(1);
        let mut elements = Vec::with_capacity(rows.len());
        for (index, row) in rows.into_iter().enumerate() {
            let editing = self.is_editing(row.number);
            elements.push(self.render_row(
                index,
                row,
                selected == Some(index) || editing,
                last == index,
                colors,
                cx,
            ));
        }

        div()
            .v_flex()
            .size_full()
            .bg(colors.background)
            .text_color(colors.text)
            .text_size(dp(14.))
            .line_height(dp(20.))
            .on_action(cx.listener(Self::change_repo))
            .on_action(cx.listener(Self::open_settings))
            .on_action(cx.listener(|this, _: &CheckForUpdates, window, cx| {
                this.check_update(true, window, cx)
            }))
            .child(
                div()
                    .key_context(ADD_CONTEXT)
                    .on_action(cx.listener(Self::focus_list))
                    .relative()
                    .h_flex()
                    .gap_1()
                    .px(dp(20.))
                    .py_1()
                    .border_b_1()
                    .border_color(colors.line)
                    .child(
                        Icon::new(AppIcon(PLUS))
                            .size(dp(18.))
                            .text_color(colors.muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .when(!suggestions.is_empty(), |input| {
                                input
                                    .key_context(SUGGESTING_CONTEXT)
                                    .on_action(cx.listener(Self::accept_suggestion))
                                    .on_action(cx.listener(Self::next_suggestion))
                                    .on_action(cx.listener(Self::previous_suggestion))
                            })
                            .child(Input::new(&self.input).appearance(false).large()),
                    )
                    .when(!suggestions.is_empty(), |header| {
                        header.child(self.render_suggestions(suggestions, colors, cx))
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .v_flex()
                            .h_full()
                            .when(!wide, |list| list.w_full())
                            .when(wide, |list| {
                                list.flex_none().w(relative(0.38)).max_w(dp(560.))
                            })
                            .child(
                                div()
                                    .h_flex()
                                    .gap(dp(2.))
                                    .px_3()
                                    .pt(dp(10.))
                                    .pb(dp(6.))
                                    .children(
                                        View::ALL.map(|view| self.render_tab(view, colors, cx)),
                                    )
                                    .child(div().flex_1())
                                    .child(
                                        Button::new("reload")
                                            .ghost()
                                            .small()
                                            .icon(
                                                Icon::new(AppIcon(RELOAD)).text_color(colors.muted),
                                            )
                                            .tooltip(tr!("list.reload"))
                                            .loading(self.loading)
                                            .disabled(self.loading)
                                            .on_click(
                                                cx.listener(|this, _, _, cx| this.reload(cx)),
                                            ),
                                    ),
                            )
                            .when(self.searching || !self.query_cache.is_empty(), |list| {
                                list.child(
                                    self.render_search(colors)
                                        .on_action(cx.listener(Self::end_search))
                                        .on_action(cx.listener(Self::focus_list)),
                                )
                            })
                            .children(
                                [&self.startup_error, &self.error]
                                    .into_iter()
                                    .flatten()
                                    .map(|error| {
                                        div()
                                            .px(dp(20.))
                                            .pb_2()
                                            .text_size(dp(13.))
                                            .text_color(colors.vermilion)
                                            .child(error.clone())
                                    }),
                            )
                            .children(self.blocked.as_ref().map(|guide| {
                                let label = match guide {
                                    Guide::NoAccess(_) | Guide::Locked => tr!("list.how_to_fix"),
                                    _ => tr!("list.log_in"),
                                };
                                div().px(dp(20.)).pb_2().flex().child(
                                    Button::new("show-guide")
                                        .outline()
                                        .small()
                                        .label(label)
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.show_blocked(cx)),
                                        ),
                                )
                            }))
                            .child(
                                div()
                                    .v_flex()
                                    .flex_1()
                                    .min_h_0()
                                    .px(dp(10.))
                                    .pb(dp(10.))
                                    .child(
                                        div()
                                            .id(("list", self.view as usize))
                                            // While editing, keys like `j` are text.
                                            .when(self.editing.is_none(), |list| {
                                                list.key_context(LIST_CONTEXT)
                                            })
                                            .track_focus(&self.list_focus)
                                            .on_action(cx.listener(Self::select_next))
                                            .on_action(cx.listener(Self::select_previous))
                                            .on_action(cx.listener(Self::toggle_done_selected))
                                            .on_action(cx.listener(Self::toggle_inbox_selected))
                                            .on_action(cx.listener(Self::toggle_priority_selected))
                                            .on_action(cx.listener(Self::edit_due_selected))
                                            .on_action(cx.listener(Self::start_search))
                                            .on_action(cx.listener(Self::end_search))
                                            .on_action(cx.listener(Self::enter_selected))
                                            .on_action(cx.listener(Self::edit_selected))
                                            .on_action(cx.listener(Self::open_selected))
                                            .on_action(cx.listener(Self::focus_input))
                                            .on_action(cx.listener(Self::refresh_page))
                                            .on_action(cx.listener(
                                                |this, _: &ShowInbox, window, cx| {
                                                    this.show(View::Inbox, window, cx)
                                                },
                                            ))
                                            .on_action(cx.listener(
                                                |this, _: &ShowOpen, window, cx| {
                                                    this.show(View::Open, window, cx)
                                                },
                                            ))
                                            .on_action(cx.listener(
                                                |this, _: &ShowDone, window, cx| {
                                                    this.show(View::Done, window, cx)
                                                },
                                            ))
                                            .v_flex()
                                            .min_h_0()
                                            .rounded(CARD_RADIUS)
                                            .border_1()
                                            .border_color(colors.line)
                                            .bg(colors.card)
                                            .overflow_y_scroll()
                                            .track_scroll(&self.scroll[self.view as usize])
                                            .children(placeholder)
                                            .children(elements),
                                    ),
                            ),
                    )
                    .when(wide, |row| row.child(self.render_page(colors, window, cx))),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x_4()
                    .gap_y_1()
                    .px(dp(20.))
                    .py_2()
                    .border_t_1()
                    .border_color(colors.line)
                    .text_size(dp(12.))
                    .text_color(colors.muted)
                    .children(
                        self.hints(focus, wide)
                            .into_iter()
                            .map(|(keys, label)| render_hint(keys, label, colors)),
                    )
                    .children(self.updating.as_ref().map(|version| {
                        div()
                            .flex_1()
                            .flex()
                            .justify_end()
                            .whitespace_nowrap()
                            .child(tr!("update.downloading", version = version))
                    }))
                    .children(self.pages.prefetch.progress().map(|(done, total)| {
                        div()
                            .flex_1()
                            .flex()
                            .justify_end()
                            .whitespace_nowrap()
                            .child(tr!("page.prefetch", done = done, total = total))
                    })),
            )
            .child(self.render_prefetch(colors))
            .into_any_element()
    }
}

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            update::tidy();
            let preferences = storage::load_preferences();
            language::apply(preferences.language.as_deref());
            bind_keys(cx);
            cx.bind_keys([KeyBinding::new(QUIT_KEY, Quit, None)]);
            cx.on_action(|_: &Quit, cx| cx.quit());
            settings::set_menus(cx);

            // On macOS the app outlives its last window, so quit explicitly.
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            let options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(None, size(px(1200.), px(760.)), cx)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Sumi".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            let (chosen, pinned, setting_error) = match github::repo_from_env() {
                Ok(Some(repo)) => (Some(repo), true, None),
                Ok(None) => (storage::load_repo(), false, None),
                Err(error) => (None, false, Some(error)),
            };
            let backend = Backend {
                create: Arc::new(github::create),
                repos: Arc::new(github::fetch_repos),
                dir: chosen.as_deref().and_then(storage::dir),
                repo: chosen,
                pinned,
                dir_for: Arc::new(storage::dir),
                remember: Arc::new(storage::save_repo),
                fetch: Arc::new(github::fetch_issues),
                apply: Arc::new(github::edit),
                login: Login::github(),
                pending: Pending::default(),
                open_page: Rc::new(web::open),
                labels: Arc::new(github::label_names),
                save_preferences: Arc::new(storage::save_preferences),
                forget_data: Rc::new(|page, cx| {
                    storage::forget_caches();
                    web::forget(page, cx);
                }),
                check_update: Arc::new(update::check),
                install_update: Arc::new(update::install),
            };
            // GPUI gives quit handlers only 200 ms, so block here until changes are sent.
            let pending = backend.pending.clone();
            cx.on_app_quit(move |_| {
                pending.wait(QUIT_TIMEOUT);
                update::relaunch_if_asked();
                async {}
            })
            .detach();
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| {
                    let mut sumi = Sumi::new(backend, preferences, window, cx);
                    sumi.startup_error = sumi.startup_error.or(setting_error.map(Into::into));
                    sumi
                })
            })
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guide::ChangeRepo;
    use std::cell::{Cell, RefCell};
    use std::sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    use auth::Poll;
    use gpui_kit::{TestAppContext, VisualTestContext, component::Root};
    use web::{Load, Page, Purpose, Report};

    fn open(cx: &mut TestAppContext) -> (Entity<Sumi>, &mut VisualTestContext) {
        open_with(Arc::new(|_| Ok(Vec::new())), cx)
    }

    fn open_with(fetch: Fetch, cx: &mut TestAppContext) -> (Entity<Sumi>, &mut VisualTestContext) {
        open_backend(fetch, Arc::new(|_, _, _| Ok(())), cx)
    }

    fn open_backend(
        fetch: Fetch,
        apply: Apply,
        cx: &mut TestAppContext,
    ) -> (Entity<Sumi>, &mut VisualTestContext) {
        let create: Create = Arc::new(|_, _| Err(not_sent()));
        open_full(fetch, apply, create, None, cx)
    }

    fn no_login() -> Login {
        Login {
            available: false,
            begin: Arc::new(|| Err("失敗".into())),
            poll: Arc::new(|_| Poll::Pending),
            forget: Arc::new(|| {}),
            source: Arc::new(|| Some(Source::Browser)),
            account: Arc::new(|| None),
        }
    }

    fn not_sent() -> SendError {
        SendError {
            message: "失敗".into(),
            maybe_sent: false,
        }
    }

    fn issue_from(number: u64, draft: &Draft) -> Issue {
        serde_json::from_value(serde_json::json!({
            "number": number, "title": draft.text, "state": "open",
            "labels": [{"name": "inbox"}], "body": draft.marker()
        }))
        .unwrap()
    }

    fn open_full(
        fetch: Fetch,
        apply: Apply,
        create: Create,
        dir: Option<PathBuf>,
        cx: &mut TestAppContext,
    ) -> (Entity<Sumi>, &mut VisualTestContext) {
        let backend = Backend {
            fetch,
            create,
            repos: Arc::new(|| Err(LoadError::Failed("失敗".into()))),
            repo: Some("o/r".into()),
            pinned: false,
            dir_for: {
                let dir = dir.clone();
                Arc::new(move |repo| Some(dir.as_ref()?.join(repo)))
            },
            remember: Arc::new(|_| Ok(())),
            dir,
            apply,
            login: no_login(),
            pending: Pending::default(),
            open_page: Rc::new(|_, _, _| Err("失敗".into())),
            labels: Arc::new(|_| Ok(vec!["dev".into(), "docs".into()])),
            save_preferences: Arc::new(|_| Ok(())),
            forget_data: Rc::new(|_, _| {}),
            check_update: Arc::new(|| Ok(None)),
            install_update: Arc::new(|_| Err("失敗".into())),
        };
        cx.update(|cx| {
            gpui_kit::init(cx);
            bind_keys(cx);
        });
        let mut sumi = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| Sumi::new(backend, Preferences::default(), window, cx));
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
            let texts: Vec<_> = sumi.drafts.iter().map(|d| d.text.as_str()).collect();
            assert_eq!(texts, ["second", "牛乳を買う"]);
            assert_eq!(sumi.input.read(cx).value(), "");
        });
    }

    #[gpui_kit::test]
    fn blank_text_is_not_added(cx: &mut TestAppContext) {
        let (sumi, cx) = open(cx);

        cx.simulate_input("  ");
        cx.simulate_keystrokes("enter");

        sumi.read_with(cx, |sumi, _| assert!(sumi.drafts.is_empty()));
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
        let (sumi, cx) = open_with(Arc::new(|_| Ok(issues())), cx);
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
        let fetch: Fetch = Arc::new(move |_| match calls.fetch_add(1, Ordering::SeqCst) {
            1 => Err(LoadError::Failed("失敗".into())),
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
        let (sumi, cx) = open_with(Arc::new(|_| Ok(priority_issues())), cx);
        cx.run_until_parked();

        sumi.read_with(cx, |sumi, _| {
            let rows = sumi.rows(View::Open);
            let numbers: Vec<_> = rows.iter().filter_map(|row| row.number).collect();
            assert_eq!(numbers, [1, 3, 2]);
            assert_eq!(rows[0].labels, ["ops"]);
        });
    }

    #[gpui_kit::test]
    fn keys_move_between_input_list_and_views(cx: &mut TestAppContext) {
        let (sumi, cx) = open_with(Arc::new(|_| Ok(priority_issues())), cx);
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
        let fetch: Fetch = Arc::new(move |_| {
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
        let apply: Apply = Arc::new(move |_, number, edit| {
            log.lock().unwrap().push((number, edit.clone()));
            Ok(())
        });
        let (sumi, cx) = open_backend(Arc::new(|_| Ok(priority_issues())), apply, cx);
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
            [
                (3, Edit::State(State::Closed)),
                (3, Edit::State(State::Open))
            ]
        );
    }

    #[gpui_kit::test]
    fn failed_completion_puts_the_todo_back(cx: &mut TestAppContext) {
        let (sumi, cx) = open_backend(
            Arc::new(|_| Ok(priority_issues())),
            Arc::new(|_, _, _| Err(EditError::Failed("失敗".into()))),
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
        let (sumi, cx) = open_with(Arc::new(|_| Ok(priority_issues())), cx);
        cx.run_until_parked();

        sumi.update_in(cx, |sumi, window, cx| {
            // As if a reload had started before the todo was completed.
            sumi.loading = true;
            sumi.toggle_done(3, window, cx);
        });
        cx.run_until_parked();
        cx.executor().advance_clock(SEAL_TIME);
        cx.run_until_parked();
        sumi.update(cx, |sumi, cx| {
            sumi.replace_issues(priority_issues(), cx);
            assert_eq!(numbers(sumi, View::Open), [1, 2]);
            assert_eq!(numbers(sumi, View::Done), [3]);
        });
    }

    #[gpui_kit::test]
    fn added_todo_becomes_an_issue(cx: &mut TestAppContext) {
        let (sumi, cx) = open_full(
            Arc::new(|_| Ok(issues())),
            Arc::new(|_, _, _| Ok(())),
            Arc::new(|_, draft| Ok(issue_from(9, draft))),
            None,
            cx,
        );
        cx.run_until_parked();

        cx.simulate_input("new");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            assert!(sumi.drafts.is_empty());
            assert_eq!(numbers(sumi, View::Inbox), [9, 3]);
            assert_eq!(selected_number(sumi), Some(9));
        });
    }

    #[gpui_kit::test]
    fn unsent_todo_survives_a_restart_and_can_be_resent(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!("sumi-test-{}", Uuid::new_v4()));
        drafts::save(&dir, &[Draft::new("a".into(), None)]).unwrap();
        let calls = AtomicUsize::new(0);
        let create: Create = Arc::new(move |_, draft| match calls.fetch_add(1, Ordering::SeqCst) {
            0 => Err(not_sent()),
            _ => Ok(issue_from(9, draft)),
        });
        let (sumi, cx) = open_full(
            Arc::new(|_| Ok(Vec::new())),
            Arc::new(|_, _, _| Ok(())),
            create,
            Some(dir.clone()),
            cx,
        );
        cx.run_until_parked();

        // Nothing is sent until asked to.
        sumi.read_with(cx, |sumi, _| assert_eq!(sumi.drafts.len(), 1));
        cx.simulate_keystrokes("escape enter");
        cx.run_until_parked();
        assert_eq!(drafts::load(&dir).unwrap().len(), 1);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(drafts::load(&dir), Ok(Vec::new()));
        sumi.read_with(cx, |sumi, _| assert_eq!(numbers(sumi, View::Inbox), [9]));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[gpui_kit::test]
    fn e_moves_an_unsent_todo_back_into_the_input(cx: &mut TestAppContext) {
        let (sumi, cx) = open(cx);
        cx.run_until_parked();

        cx.simulate_input("a");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.simulate_keystrokes("escape e");
        cx.simulate_input("b");
        sumi.read_with(cx, |sumi, cx| {
            assert!(sumi.drafts.is_empty());
            assert_eq!(sumi.input.read(cx).value(), "ab");
        });
    }

    #[gpui_kit::test]
    fn reload_settles_drafts_that_had_arrived(cx: &mut TestAppContext) {
        let (sumi, cx) = open(cx);
        cx.run_until_parked();

        sumi.update(cx, |sumi, cx| {
            let mut arrived = Draft::new("a".into(), None);
            arrived.maybe_sent = true;
            let mut missing = Draft::new("b".into(), None);
            missing.maybe_sent = true;
            sumi.drafts = vec![arrived.clone(), missing.clone()];
            // Created while the reload was running, so it is not in the fetched list.
            sumi.created = vec![issue_from(10, &missing)];
            sumi.created[0].number = 10;
            sumi.drafts[1].id = Uuid::new_v4();

            sumi.replace_issues(vec![issue_from(9, &arrived)], cx);
            assert_eq!(sumi.drafts.len(), 1);
            assert_eq!(sumi.drafts[0].text, "b");
            assert_eq!(numbers(sumi, View::Inbox), [10, 9]);
        });
    }

    #[gpui_kit::test]
    fn m_moves_between_inbox_and_open(cx: &mut TestAppContext) {
        let (sumi, cx) = open_with(Arc::new(|_| Ok(issues())), cx);
        cx.run_until_parked();

        cx.simulate_keystrokes("escape m");
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            assert!(numbers(sumi, View::Inbox).is_empty());
            assert_eq!(numbers(sumi, View::Open), [3, 2]);
            assert!(sumi.changes.is_empty());
        });

        cx.simulate_keystrokes("2 j m");
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(numbers(sumi, View::Inbox), [2]);
            assert_eq!(numbers(sumi, View::Open), [3]);
        });

        // Done todos are not moved.
        cx.simulate_keystrokes("3 m");
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(numbers(sumi, View::Done), [1]);
            assert!(sumi.issues_in(View::Done).all(|i| i.has_label(INBOX_LABEL)));
        });
    }

    #[gpui_kit::test]
    fn p_marks_a_todo_as_high_priority_and_back(cx: &mut TestAppContext) {
        let (sumi, cx) = open_with(Arc::new(|_| Ok(priority_issues())), cx);
        cx.run_until_parked();

        // The last one joins the high priority ones at the top and stays selected.
        cx.simulate_keystrokes("escape 2 j j p");
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            let rows = sumi.rows(View::Open);
            let numbers: Vec<_> = rows.iter().filter_map(|row| row.number).collect();
            assert_eq!(numbers, [2, 1, 3]);
            assert_eq!(selected_number(sumi), Some(2));
            assert!(sumi.changes.is_empty());
        });

        cx.simulate_keystrokes("p");
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(numbers(sumi, View::Open), [1, 3, 2]);
        });
    }

    fn due_issues() -> Vec<Issue> {
        let today = due::today();
        let date = |days: i64| {
            today
                .checked_add(jiff::ToSpan::days(days))
                .unwrap()
                .to_string()
        };
        let field = |value: String| {
            format!(
                r#"[{{"issue_field_name": "Target date", "data_type": "date", "value": "{value}"}}]"#
            )
        };
        serde_json::from_str(&format!(
            r#"[
                {{"number": 4, "title": "a", "state": "open", "labels": []}},
                {{"number": 3, "title": "b", "state": "open", "labels": [],
                  "issue_field_values": {}}},
                {{"number": 2, "title": "c", "state": "open", "labels": [],
                  "issue_field_values": {}}},
                {{"number": 1, "title": "d", "state": "open",
                  "labels": [{{"name": "high-priority"}}]}}
            ]"#,
            field(date(5)),
            field(date(-1)),
        ))
        .unwrap()
    }

    #[gpui_kit::test]
    fn due_dates_come_first_by_date_and_d_changes_them(cx: &mut TestAppContext) {
        let (sumi, cx) = open_with(Arc::new(|_| Ok(due_issues())), cx);
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(numbers(sumi, View::Open), [1, 2, 3, 4]);
            assert_eq!(
                sumi.rows(View::Open)[1].due,
                due::today().checked_sub(jiff::ToSpan::days(1)).ok()
            );
        });

        // The last one gets a due date for tomorrow and moves up.
        cx.simulate_keystrokes("escape 2 j j j d");
        cx.simulate_input("明日");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(numbers(sumi, View::Open), [1, 2, 4, 3]);
            assert_eq!(selected_number(sumi), Some(4));
            assert!(sumi.changes.is_empty());
        });

        // A word that is not a date stays to be fixed, and a blank clears the date.
        cx.simulate_keystrokes("d");
        cx.simulate_keystrokes("backspace");
        cx.simulate_input("someday");
        cx.simulate_keystrokes("enter");
        sumi.read_with(cx, |sumi, _| {
            assert!(sumi.error.as_ref().unwrap().contains("someday"));
            assert!(sumi.editing.as_ref().is_some_and(|editing| editing.due));
        });
        cx.simulate_keystrokes(
            "backspace backspace backspace backspace backspace backspace backspace",
        );
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(numbers(sumi, View::Open), [1, 2, 3, 4]);
        });
    }

    #[gpui_kit::test]
    fn a_due_word_in_the_input_becomes_the_due_date(cx: &mut TestAppContext) {
        let (sumi, cx) = open_with(Arc::new(|_| Ok(issues())), cx);
        cx.run_until_parked();
        sumi.update(cx, |sumi, _| {
            sumi.backend.create = Arc::new(|_, _| Err(not_sent()));
        });

        cx.simulate_input("本を返す @+3");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            let draft = &sumi.drafts[0];
            assert_eq!(draft.text, "本を返す");
            assert_eq!(
                draft.due,
                due::today().checked_add(jiff::ToSpan::days(3)).ok()
            );
        });
    }

    #[gpui_kit::test]
    fn a_new_release_is_offered_once_and_enter_installs_it(cx: &mut TestAppContext) {
        use gpui_kit::component::WindowExt as _;
        let (sumi, cx) = open(cx);
        cx.run_until_parked();
        let installs = Arc::new(AtomicUsize::new(0));
        sumi.update(cx, |sumi, _| {
            sumi.backend.check_update = Arc::new(|| {
                Ok(Some(Release {
                    version: "9.0.0".into(),
                    page: "https://example.com".into(),
                    download: Some(update::Download {
                        zip: "https://example.com/zip".into(),
                        checksum: "https://example.com/sum".into(),
                    }),
                }))
            });
            let installs = installs.clone();
            sumi.backend.install_update = Arc::new(move |_| {
                installs.fetch_add(1, Ordering::SeqCst);
                Err("失敗".into())
            });
        });

        sumi.update_in(cx, |sumi, window, cx| sumi.check_update(false, window, cx));
        cx.run_until_parked();
        assert!(cx.update(|window, cx| window.has_active_dialog(cx)));

        // Later: the automatic check does not ask again for the same version.
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        sumi.update_in(cx, |sumi, window, cx| sumi.check_update(false, window, cx));
        cx.run_until_parked();
        assert!(!cx.update(|window, cx| window.has_active_dialog(cx)));

        // Asking from the menu does, and enter installs it.
        cx.dispatch_action(CheckForUpdates);
        cx.run_until_parked();
        assert!(cx.update(|window, cx| window.has_active_dialog(cx)));
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(installs.load(Ordering::SeqCst), 1);
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(sumi.updating, None);
            assert!(sumi.error.as_ref().unwrap().contains("失敗"));
        });
    }

    #[gpui_kit::test]
    fn slash_narrows_the_list_and_escape_brings_it_back(cx: &mut TestAppContext) {
        let (sumi, cx) = open_with(Arc::new(|_| Ok(priority_issues())), cx);
        cx.run_until_parked();

        cx.simulate_keystrokes("escape 2 /");
        cx.simulate_input("#dev");
        sumi.read_with(cx, |sumi, _| {
            let rows = sumi.rows(View::Open);
            assert_eq!(
                rows.iter().filter_map(|row| row.number).collect::<Vec<_>>(),
                [3]
            );
        });

        // Keys work on what was found, and the search stays until escape.
        cx.simulate_keystrokes("enter p");
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(sumi.rows(View::Open).len(), 1);
            assert!(sumi.rows(View::Open)[0].priority);
        });

        cx.simulate_keystrokes("escape");
        sumi.read_with(cx, |sumi, cx| {
            assert!(!sumi.searching);
            assert_eq!(sumi.search.read(cx).value(), "");
            assert_eq!(sumi.rows(View::Open).len(), 3);
            assert_eq!(selected_number(sumi), Some(3));
        });
    }

    #[gpui_kit::test]
    fn hash_offers_labels_and_tab_takes_one(cx: &mut TestAppContext) {
        let (sumi, cx) = open_with(Arc::new(|_| Ok(priority_issues())), cx);
        cx.run_until_parked();

        cx.simulate_input("fix #d");
        sumi.read_with(cx, |sumi, cx| {
            assert_eq!(sumi.suggestions(cx), ["dev", "docs"]);
        });
        cx.simulate_keystrokes("down tab");
        cx.simulate_input("now");
        sumi.read_with(cx, |sumi, cx| {
            assert_eq!(sumi.input.read(cx).value(), "fix #docs now");
            assert!(sumi.suggestions(cx).is_empty());
        });

        // Enter takes the label instead of adding the todo.
        cx.simulate_input(" #o");
        cx.simulate_keystrokes("enter");
        sumi.read_with(cx, |sumi, cx| {
            assert_eq!(sumi.input.read(cx).value(), "fix #docs now #ops ");
            assert!(sumi.drafts.is_empty());
        });
    }

    #[gpui_kit::test]
    fn failed_move_puts_the_todo_back(cx: &mut TestAppContext) {
        let (sumi, cx) = open_backend(
            Arc::new(|_| Ok(issues())),
            Arc::new(|_, _, _| Err(EditError::Failed("失敗".into()))),
            cx,
        );
        cx.run_until_parked();

        cx.simulate_keystrokes("escape m");
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(numbers(sumi, View::Inbox), [3]);
            assert!(sumi.error.as_ref().unwrap().contains("to Open"));
            assert!(sumi.changes.is_empty());
        });
    }

    #[gpui_kit::test]
    fn stale_reload_keeps_both_a_move_and_a_completion(cx: &mut TestAppContext) {
        let (sumi, cx) = open_with(Arc::new(|_| Ok(issues())), cx);
        cx.run_until_parked();

        sumi.update(cx, |sumi, _| sumi.loading = true);
        cx.simulate_keystrokes("escape m");
        cx.run_until_parked();
        sumi.update_in(cx, |sumi, window, cx| sumi.toggle_done(3, window, cx));
        cx.run_until_parked();
        cx.executor().advance_clock(SEAL_TIME);
        cx.run_until_parked();
        sumi.update(cx, |sumi, cx| {
            sumi.replace_issues(issues(), cx);
            assert_eq!(numbers(sumi, View::Done), [3, 1]);
            let issue = sumi.issues_in(View::Done).next().unwrap();
            assert!(!issue.has_label(INBOX_LABEL));
        });
    }

    #[gpui_kit::test]
    fn cached_list_shows_before_github_answers_and_when_it_fails(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!("sumi-test-{}", Uuid::new_v4()));
        storage::save_cache(&dir, &issues());
        let create: Create = Arc::new(|_, _| Err(not_sent()));
        let (sumi, cx) = open_full(
            Arc::new(|_| Err(LoadError::Failed("失敗".into()))),
            Arc::new(|_, _, _| Ok(())),
            create,
            Some(dir.clone()),
            cx,
        );
        sumi.update(cx, |sumi, _| assert_eq!(numbers(sumi, View::Inbox), [3]));

        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(numbers(sumi, View::Inbox), [3]);
            let error = sumi.error.as_ref().unwrap();
            assert!(error.contains("失敗") && error.contains("previous list"));
        });
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[gpui_kit::test]
    fn cache_follows_fetches_and_confirmed_edits(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!("sumi-test-{}", Uuid::new_v4()));
        let calls = AtomicUsize::new(0);
        let (_, cx) = open_full(
            Arc::new(|_| Ok(issues())),
            Arc::new(move |_, _, _| match calls.fetch_add(1, Ordering::SeqCst) {
                0 => Err(EditError::Failed("失敗".into())),
                _ => Ok(()),
            }),
            Arc::new(|_, draft| Ok(issue_from(9, draft))),
            Some(dir.clone()),
            cx,
        );
        cx.run_until_parked();
        let cached = || storage::load_cache(&dir).unwrap();
        let find = |number| cached().into_iter().find(|i| i.number == number).unwrap();
        assert_eq!(cached().len(), 3);

        cx.simulate_keystrokes("escape m");
        cx.run_until_parked();
        assert!(find(3).has_label(INBOX_LABEL));
        cx.simulate_keystrokes("m");
        cx.run_until_parked();
        assert!(!find(3).has_label(INBOX_LABEL));

        cx.simulate_keystrokes("2 x");
        cx.run_until_parked();
        cx.executor().advance_clock(SEAL_TIME);
        cx.run_until_parked();
        // The todo that was already selected there stays selected.
        assert_eq!(find(2).state, State::Closed);

        cx.simulate_keystrokes("n");
        cx.simulate_input("new");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(find(9).title, "new");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn title(sumi: &Sumi, number: u64) -> String {
        let issue = sumi.issues.iter().flatten().find(|i| i.number == number);
        issue.unwrap().title.clone()
    }

    #[gpui_kit::test]
    fn e_edits_the_title_in_place(cx: &mut TestAppContext) {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let log = sent.clone();
        let apply: Apply = Arc::new(move |_, number, edit| {
            log.lock().unwrap().push((number, edit.clone()));
            Ok(())
        });
        let (sumi, cx) = open_backend(Arc::new(|_| Ok(issues())), apply, cx);
        cx.run_until_parked();

        // Escape drops the change, and an unchanged title is not sent.
        cx.simulate_keystrokes("escape e");
        cx.simulate_input("j");
        cx.simulate_keystrokes("escape e enter");
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| assert_eq!(title(sumi, 3), "a"));
        assert!(sent.lock().unwrap().is_empty());

        // Keys of the list are text here. Switching views saves.
        cx.simulate_keystrokes("e");
        cx.simulate_input("jx2");
        cx.simulate_keystrokes("enter 2 e");
        cx.simulate_input("!");
        sumi.update_in(cx, |sumi, window, cx| sumi.show(View::Inbox, window, cx));
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(title(sumi, 3), "ajx2");
            assert_eq!(title(sumi, 2), "b!");
            assert!(sumi.editing.is_none());
        });
        let edit = |from: &str, to: &str| {
            Edit::All(vec![Edit::Title {
                from: from.into(),
                to: to.into(),
            }])
        };
        assert_eq!(
            *sent.lock().unwrap(),
            [(3, edit("a", "ajx2")), (2, edit("b", "b!"))]
        );
    }

    #[gpui_kit::test]
    fn labels_and_a_due_date_can_be_typed_while_editing(cx: &mut TestAppContext) {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let log = sent.clone();
        let apply: Apply = Arc::new(move |_, _, edit| {
            let mut log = log.lock().unwrap();
            log.push(edit.clone());
            match log.len() {
                1 => Err(EditError::Failed("失敗".into())),
                _ => Ok(()),
            }
        });
        let (sumi, cx) = open_backend(Arc::new(|_| Ok(issues())), apply, cx);
        cx.run_until_parked();
        let tomorrow = due::today().checked_add(jiff::ToSpan::days(1)).ok();
        let state = |sumi: &Sumi| {
            let issue = sumi.issues.iter().flatten().find(|i| i.number == 3);
            let issue = issue.unwrap();
            (issue.title.clone(), issue.has_label("dev"), issue.due())
        };

        // All of it is put back if it cannot be saved, and the words are there to try again.
        cx.simulate_keystrokes("escape e");
        cx.simulate_input("b #dev #none @明日 @someone");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, cx| {
            assert_eq!(state(sumi), ("a".into(), false, None));
            assert_eq!(
                sumi.title_input.read(cx).value(),
                "ab #dev #none @明日 @someone"
            );
        });

        // Words that are neither a label nor a date stay in the title.
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let title = "ab #none @someone".to_string();
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(state(sumi), (title.clone(), true, tomorrow));
            assert!(sumi.changes.is_empty());
        });
        let expected = Edit::All(vec![
            Edit::Title {
                from: "a".into(),
                to: title.clone(),
            },
            Edit::Label("dev".into(), true),
            Edit::Due(tomorrow),
        ]);
        assert_eq!(*sent.lock().unwrap(), [expected.clone(), expected]);

        // Only what is new is sent.
        cx.simulate_keystrokes("e");
        cx.simulate_input(" #dev @今日");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let today = Some(due::today());
        sumi.read_with(cx, |sumi, _| assert_eq!(state(sumi), (title, true, today)));
        assert_eq!(
            sent.lock().unwrap().last(),
            Some(&Edit::All(vec![Edit::Due(today)]))
        );
    }

    #[gpui_kit::test]
    fn title_changed_elsewhere_is_shown_and_can_be_edited_again(cx: &mut TestAppContext) {
        let calls = AtomicUsize::new(0);
        let apply: Apply = Arc::new(
            move |_, _, edit| match calls.fetch_add(1, Ordering::SeqCst) {
                0 => Err(EditError::TitleChanged("latest".into())),
                _ => {
                    assert_eq!(
                        *edit,
                        Edit::All(vec![Edit::Title {
                            from: "latest".into(),
                            to: "ab".into()
                        }])
                    );
                    Ok(())
                }
            },
        );
        let (sumi, cx) = open_backend(Arc::new(|_| Ok(issues())), apply, cx);
        cx.run_until_parked();

        cx.simulate_keystrokes("escape e");
        cx.simulate_input("b");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, cx| {
            assert_eq!(title(sumi, 3), "latest");
            assert!(sumi.error.as_ref().unwrap().contains("latest"));
            assert_eq!(sumi.title_input.read(cx).value(), "ab");
        });

        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(title(sumi, 3), "ab");
            assert!(sumi.error.is_none());
        });
    }

    #[gpui_kit::test]
    fn editing_ends_if_the_todo_leaves_the_view(cx: &mut TestAppContext) {
        let (sumi, cx) = open_with(Arc::new(|_| Ok(issues())), cx);
        cx.run_until_parked();

        cx.simulate_keystrokes("escape e");
        cx.simulate_input("bc");
        sumi.update(cx, |sumi, cx| {
            let mut issues = issues();
            issues[0].set_label(INBOX_LABEL, false);
            sumi.replace_issues(issues, cx);
            assert!(sumi.editing.is_none());
            assert!(sumi.error.as_ref().unwrap().contains("abc"));
        });
        cx.run_until_parked();
        // The keyboard goes back to the list.
        cx.simulate_keystrokes("2");
        sumi.read_with(cx, |sumi, _| assert_eq!(sumi.view, View::Open));
    }

    #[gpui_kit::test]
    fn o_opens_the_issue(cx: &mut TestAppContext) {
        let (_, cx) = open_with(Arc::new(|_| Ok(issues())), cx);
        cx.run_until_parked();

        cx.simulate_keystrokes("escape o");
        assert_eq!(
            cx.opened_url().as_deref(),
            Some("https://github.com/o/r/issues/3")
        );
    }

    /// Signed out until `access` says otherwise.
    fn open_signed_out(
        login: Login,
        access: Arc<Mutex<Result<(), LoadError>>>,
        cx: &mut TestAppContext,
    ) -> (Entity<Sumi>, &mut VisualTestContext) {
        let fetch: Fetch = Arc::new(move |_| match &*access.lock().unwrap() {
            Ok(()) => Ok(issues()),
            Err(LoadError::NoAccess(source)) => Err(LoadError::NoAccess(*source)),
            Err(_) => Err(LoadError::SignedOut { refused: false }),
        });
        let (sumi, cx) = open_with(fetch, cx);
        sumi.update(cx, |sumi, _| sumi.backend.login = login);
        cx.run_until_parked();
        (sumi, cx)
    }

    fn signed_out() -> Arc<Mutex<Result<(), LoadError>>> {
        Arc::new(Mutex::new(Err(LoadError::SignedOut { refused: false })))
    }

    #[gpui_kit::test]
    fn browser_login_leads_to_the_list(cx: &mut TestAppContext) {
        let access = signed_out();
        let polls = Arc::new(AtomicUsize::new(0));
        let (granted, count) = (access.clone(), polls.clone());
        let login = Login {
            available: true,
            begin: Arc::new(|| {
                let json = r#"{"device_code": "d", "user_code": "AB-CD", "interval": 5}"#;
                Ok(serde_json::from_str(json).unwrap())
            }),
            poll: Arc::new(move |_| match count.fetch_add(1, Ordering::SeqCst) {
                0 => Poll::SlowDown(10),
                _ => {
                    *granted.lock().unwrap() = Err(LoadError::NoAccess(Source::Browser));
                    Poll::Done
                }
            }),
            forget: Arc::new(|| {}),
            source: Arc::new(|| None),
            account: Arc::new(|| None),
        };
        let (sumi, cx) = open_signed_out(login, access.clone(), cx);
        sumi.read_with(cx, |sumi, _| assert_eq!(sumi.guide, Some(Guide::Start)));

        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(sumi.guide, Some(Guide::Waiting("AB-CD".into())));
        });
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied.as_deref(), Some("AB-CD"));
        assert_eq!(
            cx.opened_url().as_deref(),
            Some("https://github.com/login/device")
        );

        // The second poll waits for the longer interval.
        cx.executor().advance_clock(Duration::from_secs(5));
        cx.executor().advance_clock(Duration::from_secs(5));
        assert_eq!(polls.load(Ordering::SeqCst), 1);
        cx.executor().advance_clock(Duration::from_secs(5));
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(sumi.guide, Some(Guide::NoAccess(Source::Browser)));
        });

        // Coming back after giving access is enough.
        *access.lock().unwrap() = Ok(());
        sumi.update(cx, |sumi, cx| sumi.check_again(cx));
        cx.run_until_parked();
        cx.simulate_input("a");
        sumi.read_with(cx, |sumi, cx| {
            assert_eq!(sumi.guide, None);
            assert_eq!(numbers(sumi, View::Inbox), [3]);
            assert_eq!(sumi.input.read(cx).value(), "a");
        });
    }

    #[gpui_kit::test]
    fn escape_stops_the_browser_login(cx: &mut TestAppContext) {
        let polls = Arc::new(AtomicUsize::new(0));
        let count = polls.clone();
        let login = Login {
            available: true,
            begin: Arc::new(|| {
                let json = r#"{"device_code": "d", "user_code": "AB-CD", "interval": 5}"#;
                Ok(serde_json::from_str(json).unwrap())
            }),
            poll: Arc::new(move |_| {
                count.fetch_add(1, Ordering::SeqCst);
                Poll::Pending
            }),
            forget: Arc::new(|| {}),
            source: Arc::new(|| None),
            account: Arc::new(|| None),
        };
        let (sumi, cx) = open_signed_out(login, signed_out(), cx);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.simulate_keystrokes("escape");
        cx.executor().advance_clock(Duration::from_secs(60));
        sumi.read_with(cx, |sumi, _| assert_eq!(sumi.guide, Some(Guide::Start)));
        assert_eq!(polls.load(Ordering::SeqCst), 0);
    }

    #[gpui_kit::test]
    fn gh_login_is_noticed_without_a_browser_login(cx: &mut TestAppContext) {
        let access = signed_out();
        let (sumi, cx) = open_signed_out(no_login(), access.clone(), cx);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(sumi.guide, Some(Guide::Start));
            assert!(sumi.error.is_none());
        });

        *access.lock().unwrap() = Ok(());
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| assert_eq!(sumi.guide, None));
    }

    #[gpui_kit::test]
    fn unreadable_login_is_not_retried_uninvited(cx: &mut TestAppContext) {
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let fetch: Fetch = Arc::new(move |_| match count.fetch_add(1, Ordering::SeqCst) {
            0 | 1 => Err(LoadError::Locked),
            _ => Ok(issues()),
        });
        let (sumi, cx) = open_with(fetch, cx);
        cx.run_until_parked();

        // Closing the question from the OS brings the window back to the front.
        let before = calls.load(Ordering::SeqCst);
        for _ in 0..3 {
            cx.deactivate_window();
            cx.update(|window, _| window.activate_window());
            cx.run_until_parked();
        }
        assert_eq!((before, calls.load(Ordering::SeqCst)), (1, 1));
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(sumi.guide, Some(Guide::Locked));
            assert!(sumi.error.is_none());
        });

        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| assert_eq!(sumi.guide, Some(Guide::Locked)));
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(sumi.guide, None);
            assert_eq!(numbers(sumi, View::Inbox), [3]);
        });
    }

    #[gpui_kit::test]
    fn guide_does_not_cover_a_list_uninvited(cx: &mut TestAppContext) {
        let access = Arc::new(Mutex::new(Ok(())));
        let (sumi, cx) = open_signed_out(no_login(), access.clone(), cx);
        *access.lock().unwrap() = Err(LoadError::SignedOut { refused: false });
        sumi.update(cx, |sumi, cx| sumi.reload(cx));
        cx.run_until_parked();
        sumi.update(cx, |sumi, cx| {
            assert_eq!(sumi.guide, None);
            assert_eq!(numbers(sumi, View::Inbox), [3]);
            assert!(sumi.error.is_some());
            sumi.show_blocked(cx);
            assert_eq!(sumi.guide, Some(Guide::Start));
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("escape");
        sumi.read_with(cx, |sumi, _| assert_eq!(sumi.guide, None));
    }

    fn repo(name: &str, private: bool) -> Repo {
        let json = format!(r#"{{"full_name": "{name}", "private": {private}}}"#);
        serde_json::from_str(&json).unwrap()
    }

    #[gpui_kit::test]
    fn first_run_asks_for_a_repository(cx: &mut TestAppContext) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        let fetch: Fetch = Arc::new(move |repo| {
            log.lock().unwrap().push(repo.to_string());
            Ok(issues())
        });
        let (sumi, cx) = open_with(fetch, cx);
        cx.run_until_parked();
        let remembered = Arc::new(Mutex::new(None));
        let log = remembered.clone();
        sumi.update(cx, |sumi, cx| {
            sumi.backend.repo = None;
            sumi.backend.repos = Arc::new(|| {
                let repos = vec![
                    repo("o/todos", true),
                    repo("o/app", false),
                    repo("o/api", true),
                ];
                Ok((repos, Source::GitHubCli))
            });
            sumi.backend.remember = Arc::new(move |repo| {
                *log.lock().unwrap() = Some(repo.to_string());
                Ok(())
            });
            sumi.open_repo();
            sumi.reload(cx);
        });
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| assert_eq!(sumi.guide, Some(Guide::Choose)));

        // There is nothing to go back to yet.
        cx.simulate_keystrokes("escape");
        cx.simulate_input("ap");
        cx.simulate_keystrokes("down down enter");
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(sumi.guide, None);
            assert_eq!(sumi.backend.repo.as_deref(), Some("o/api"));
            assert_eq!(numbers(sumi, View::Inbox), [3]);
        });
        assert_eq!(remembered.lock().unwrap().as_deref(), Some("o/api"));
        assert_eq!(*asked.lock().unwrap(), ["o/r", "o/api"]);
        cx.simulate_input("a");
        sumi.read_with(cx, |sumi, cx| assert_eq!(sumi.input.read(cx).value(), "a"));
    }

    #[gpui_kit::test]
    fn repository_can_be_changed_by_typing_its_name(cx: &mut TestAppContext) {
        let fetch: Fetch = Arc::new(|repo| Ok(if repo == "o/r" { issues() } else { Vec::new() }));
        let (sumi, cx) = open_with(fetch, cx);
        cx.run_until_parked();

        // A todo that could not be sent belongs to the first repository.
        cx.simulate_input("a");
        cx.simulate_keystrokes("enter");
        cx.dispatch_action(ChangeRepo);
        cx.run_until_parked();
        cx.simulate_keystrokes("escape");
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(sumi.guide, None);
            assert_eq!(sumi.drafts.len(), 1);
        });

        cx.dispatch_action(ChangeRepo);
        cx.simulate_input("o/other");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(sumi.backend.repo.as_deref(), Some("o/other"));
            assert!(sumi.drafts.is_empty());
            assert!(numbers(sumi, View::Inbox).is_empty());
        });
    }

    #[gpui_kit::test]
    fn settings_change_at_once_and_return_to_the_list(cx: &mut TestAppContext) {
        let (sumi, cx) = open_with(Arc::new(|_| Ok(issues())), cx);
        cx.run_until_parked();
        let saved = Arc::new(Mutex::new(Vec::new()));
        let log = saved.clone();
        sumi.update(cx, |sumi, _| {
            sumi.backend.save_preferences = Arc::new(move |preferences| {
                log.lock().unwrap().push(preferences.clone());
                Ok(())
            });
        });
        let dark = |cx: &mut VisualTestContext| cx.update(|_, cx| cx.theme().is_dark());

        cx.simulate_keystrokes(SETTINGS_KEY);
        cx.simulate_keystrokes("right right right");
        assert!(dark(cx));
        cx.simulate_keystrokes("left");
        assert!(!dark(cx));
        cx.simulate_keystrokes("down right");
        assert_eq!(cx.update(|_, cx| cx.theme().font_size), px(18.));
        cx.simulate_keystrokes("down right");
        // A reload that ends meanwhile does not close the settings.
        sumi.update(cx, |sumi, cx| sumi.reload(cx));
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(sumi.guide, Some(Guide::Settings));
            assert_eq!(sumi.preferences, *saved.lock().unwrap().last().unwrap());
            assert_eq!(sumi.preferences.language.as_deref(), Some("en"));
            assert_eq!(saved.lock().unwrap().len(), 5);
        });

        cx.simulate_keystrokes("down down enter");
        sumi.read_with(cx, |sumi, _| assert_eq!(sumi.guide, Some(Guide::Choose)));
        cx.simulate_keystrokes("escape");
        cx.simulate_input("a");
        sumi.read_with(cx, |sumi, cx| {
            assert_eq!(sumi.guide, None);
            assert_eq!(sumi.input.read(cx).value(), "a");
        });
    }

    #[gpui_kit::test]
    fn logging_out_lasts_until_the_user_logs_in(cx: &mut TestAppContext) {
        let fetches = Arc::new(AtomicUsize::new(0));
        let count = fetches.clone();
        let fetch: Fetch = Arc::new(move |_| {
            count.fetch_add(1, Ordering::SeqCst);
            Ok(issues())
        });
        let (sumi, cx) = open_with(fetch, cx);
        cx.run_until_parked();
        let forgotten = Arc::new(AtomicUsize::new(0));
        let (login, data) = (forgotten.clone(), Rc::new(Cell::new(0)));
        let cleared = data.clone();
        sumi.update(cx, |sumi, _| {
            sumi.backend.login.forget = Arc::new(move || {
                login.fetch_add(1, Ordering::SeqCst);
            });
            sumi.backend.forget_data = Rc::new(move |_, _| cleared.set(cleared.get() + 1));
        });

        cx.simulate_keystrokes(SETTINGS_KEY);
        cx.simulate_keystrokes("down down down down down enter");
        cx.run_until_parked();
        assert_eq!((forgotten.load(Ordering::SeqCst), data.get()), (1, 1));
        // Another login on this computer is not used just because the window is back in front.
        sumi.update(cx, |sumi, cx| sumi.check_again(cx));
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(sumi.guide, Some(Guide::Start));
            assert!(sumi.issues.is_none() && sumi.preferences.logged_out);
        });
        assert_eq!(fetches.load(Ordering::SeqCst), 1);

        // Without the browser login, this checks for one from the GitHub CLI.
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(sumi.guide, None);
            assert!(!sumi.preferences.logged_out);
        });
    }

    #[gpui_kit::test]
    fn another_account_replaces_the_current_one_only_when_done(cx: &mut TestAppContext) {
        let (sumi, cx) = open_with(Arc::new(|_| Ok(issues())), cx);
        cx.run_until_parked();
        let cleared = Rc::new(Cell::new(0));
        let count = cleared.clone();
        sumi.update(cx, |sumi, _| {
            sumi.backend.login.available = true;
            sumi.backend.login.begin = Arc::new(|| {
                let json = r#"{"device_code": "d", "user_code": "AB-CD", "interval": 5}"#;
                Ok(serde_json::from_str(json).unwrap())
            });
            sumi.backend.login.poll = Arc::new(|_| Poll::Done);
            sumi.backend.forget_data = Rc::new(move |_, _| count.set(count.get() + 1));
        });
        let switch = |cx: &mut VisualTestContext| {
            cx.simulate_keystrokes(SETTINGS_KEY);
            cx.simulate_keystrokes("down down down down down enter");
            cx.run_until_parked();
        };

        switch(cx);
        cx.simulate_keystrokes("escape");
        sumi.read_with(cx, |sumi, _| assert_eq!(sumi.guide, None));
        assert_eq!(cleared.get(), 0);

        switch(cx);
        cx.executor().advance_clock(Duration::from_secs(5));
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| {
            assert_eq!(sumi.guide, None);
            assert_eq!(numbers(sumi, View::Inbox), [3]);
        });
        assert_eq!(cleared.get(), 1);

        // Logging in again to the same account keeps the page's login, whatever the case.
        let accounts = Arc::new(Mutex::new(vec!["guan", "Guan", "guan", "other"]));
        sumi.update(cx, |sumi, _| {
            sumi.backend.login.account =
                Arc::new(move || Some(accounts.lock().unwrap().remove(0).into()));
        });
        switch(cx);
        cx.executor().advance_clock(Duration::from_secs(5));
        cx.run_until_parked();
        assert_eq!(cleared.get(), 1);

        switch(cx);
        cx.executor().advance_clock(Duration::from_secs(5));
        cx.run_until_parked();
        assert_eq!(cleared.get(), 2);
    }

    #[gpui_kit::test]
    fn repository_stays_while_something_is_being_sent(cx: &mut TestAppContext) {
        let (sumi, cx) = open_with(Arc::new(|_| Ok(issues())), cx);
        cx.run_until_parked();
        sumi.update(cx, |sumi, _| {
            let mut draft = Draft::new("a".into(), None);
            draft.sending = true;
            sumi.drafts = vec![draft];
        });
        cx.dispatch_action(ChangeRepo);
        cx.simulate_input("o/other");
        cx.simulate_keystrokes("enter");
        sumi.update(cx, |sumi, _| {
            assert_eq!(sumi.backend.repo.as_deref(), Some("o/r"));
            assert!(sumi.error.is_some());
            sumi.guide = None;
            sumi.backend.pinned = true;
        });
        cx.run_until_parked();

        // SUMI_REPO wins over choosing.
        cx.dispatch_action(ChangeRepo);
        sumi.read_with(cx, |sumi, _| assert_eq!(sumi.guide, None));
    }

    /// A page that only notes what it was asked to load.
    struct FakePage {
        number: u64,
        log: Rc<RefCell<Vec<(u64, String, Load)>>>,
        url: RefCell<String>,
        focus: FocusHandle,
    }

    impl Page for FakePage {
        fn load(&self, url: &str, how: Load) {
            self.url.replace(url.into());
            let url = url.trim_start_matches("https://github.com/").into();
            self.log.borrow_mut().push((self.number, url, how));
        }

        fn url(&self) -> Option<String> {
            Some(self.url.borrow().clone())
        }

        fn apply(&self, _: &Preferences) {}

        #[cfg(windows)]
        fn clear(&self) {}

        fn element(&self) -> gpui_kit::AnyElement {
            div().track_focus(&self.focus).into_any_element()
        }

        fn focus_handle(&self, _: &App) -> FocusHandle {
            self.focus.clone()
        }
    }

    type PageLog = Rc<RefCell<Vec<(u64, String, Load)>>>;
    type Reports = Rc<RefCell<Vec<Report>>>;

    /// Pages are numbered in the order they were opened.
    fn fake_pages(sumi: &Entity<Sumi>, cx: &mut VisualTestContext) -> (PageLog, Reports) {
        let log = PageLog::default();
        let reports = Reports::default();
        let (pages, all) = (log.clone(), reports.clone());
        sumi.update(cx, |sumi, _| {
            sumi.backend.open_page = Rc::new(move |report, purpose, cx| {
                if purpose == Purpose::Prefetch {
                    return Err("失敗".into());
                }
                all.borrow_mut().push(report);
                let number = all.borrow().len() as u64;
                let focus = cx.update(|_, cx| cx.focus_handle()).unwrap();
                Ok(Rc::new(FakePage {
                    number,
                    log: pages.clone(),
                    url: RefCell::default(),
                    focus,
                }))
            });
        });
        (log, reports)
    }

    fn settle(cx: &mut VisualTestContext) {
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
    }

    fn ready(number: u64, title: &str, signed_in: bool) -> web::Event {
        let url = github::issue_url("o/r", number);
        let ready = serde_json::json!({"url": url, "title": title, "signed_in": signed_in});
        web::Event::Message(serde_json::json!({"ready": ready}).to_string())
    }

    fn dated_issues(dates: [&str; 2]) -> Vec<Issue> {
        serde_json::from_value(serde_json::json!([
            {"number": 8, "title": "a", "state": "open", "labels": [], "updated_at": dates[0]},
            {"number": 7, "title": "b", "state": "open", "labels": [], "updated_at": dates[1]},
        ]))
        .unwrap()
    }

    #[gpui_kit::test]
    fn the_page_follows_the_selection_and_stays_open(cx: &mut TestAppContext) {
        let (sumi, cx) = open_with(Arc::new(|_| Ok(dated_issues(["1", "1"]))), cx);
        let (log, reports) = fake_pages(&sumi, cx);
        cx.run_until_parked();
        assert!(log.borrow().is_empty());

        // Passing over a row quickly does not load its page.
        cx.simulate_keystrokes("escape 2 j");
        settle(cx);
        let loaded = |page, number, how| (page, format!("o/r/issues/{number}"), how);
        assert_eq!(*log.borrow(), [loaded(1, 7, Load::Fresh)]);
        reports.borrow()[0](web::Event::Finished);

        cx.simulate_keystrokes("k");
        settle(cx);
        reports.borrow()[1](web::Event::Finished);
        cx.simulate_keystrokes("j");
        settle(cx);
        assert_eq!(log.borrow().len(), 2, "{:?}", log.borrow());

        cx.simulate_keystrokes("r");
        assert_eq!(log.borrow()[2], loaded(1, 7, Load::Fresh));

        // The keyboard goes into the page and comes back.
        cx.simulate_keystrokes("enter");
        cx.update(|window, cx| assert!(sumi.read(cx).pages.is_focused(window, cx)));
        cx.simulate_keystrokes("escape k");
        sumi.read_with(cx, |sumi, _| assert_eq!(selected_number(sumi), Some(8)));
    }

    #[gpui_kit::test]
    fn coming_back_reloads_an_old_list_only(cx: &mut TestAppContext) {
        let fetches = Arc::new(AtomicUsize::new(0));
        let count = fetches.clone();
        let fetch: Fetch = Arc::new(move |_| {
            count.fetch_add(1, Ordering::SeqCst);
            Ok(issues())
        });
        let (sumi, cx) = open_with(fetch, cx);
        cx.run_until_parked();
        let before = fetches.load(Ordering::SeqCst);
        let come_back = |cx: &mut VisualTestContext| {
            cx.deactivate_window();
            cx.update(|window, _| window.activate_window());
            cx.run_until_parked();
            fetches.load(Ordering::SeqCst) - before
        };
        assert_eq!(come_back(cx), 0);

        let age = |sumi: &mut Sumi| {
            sumi.loaded_at = SystemTime::now().checked_sub(RELOAD_AFTER);
        };
        sumi.update(cx, |sumi, _| age(sumi));
        assert_eq!(come_back(cx), 1);
        assert_eq!(come_back(cx), 1);

        // A login that cannot be read is not tried again uninvited.
        sumi.update(cx, |sumi, _| {
            age(sumi);
            sumi.blocked = Some(Guide::Locked);
        });
        assert_eq!(come_back(cx), 1);
    }

    #[gpui_kit::test]
    fn a_half_written_comment_is_not_lost(cx: &mut TestAppContext) {
        let date = Arc::new(Mutex::new("1"));
        let current = date.clone();
        let fetch: Fetch = Arc::new(move |_| Ok(dated_issues([*current.lock().unwrap(), "1"])));
        let (sumi, cx) = open_with(fetch, cx);
        let (log, reports) = fake_pages(&sumi, cx);
        cx.run_until_parked();
        cx.simulate_keystrokes("escape 2");
        settle(cx);
        let report = |event| reports.borrow()[0](event);
        let writing =
            |on: bool| web::Event::Message(serde_json::json!({ "writing": on }).to_string());
        report(web::Event::Finished);
        report(writing(true));
        cx.run_until_parked();

        *date.lock().unwrap() = "2";
        sumi.update(cx, |sumi, cx| sumi.reload(cx));
        settle(cx);
        cx.simulate_keystrokes("j k");
        settle(cx);
        let loads = || log.borrow().iter().filter(|load| load.0 == 1).count();
        assert_eq!(loads(), 1);

        // Once it is sent, the page catches up.
        report(writing(false));
        cx.run_until_parked();
        assert_eq!(loads(), 2);
    }

    #[gpui_kit::test]
    fn entering_a_page_waits_until_it_is_open(cx: &mut TestAppContext) {
        let (sumi, cx) = open_with(Arc::new(|_| Ok(dated_issues(["1", "1"]))), cx);
        let (_, reports) = fake_pages(&sumi, cx);
        cx.run_until_parked();
        cx.simulate_keystrokes("escape 2 j enter");
        settle(cx);
        // Until something is drawn, the page is hidden and cannot take the keyboard.
        cx.update(|window, cx| assert!(!sumi.read(cx).pages.is_focused(window, cx)));
        reports.borrow()[0](web::Event::Finished);
        cx.run_until_parked();
        cx.update(|window, cx| assert!(sumi.read(cx).pages.is_focused(window, cx)));
    }

    #[gpui_kit::test]
    fn a_spare_web_view_waits_for_the_next_page(cx: &mut TestAppContext) {
        let (sumi, cx) = open_with(Arc::new(|_| Ok(dated_issues(["1", "1"]))), cx);
        let (log, reports) = fake_pages(&sumi, cx);
        cx.run_until_parked();
        cx.simulate_keystrokes("escape 2");
        settle(cx);
        settle(cx);
        // One for the page shown, and one spare that loads nothing yet.
        assert_eq!(reports.borrow().len(), 2);
        assert_eq!(log.borrow().len(), 1);

        cx.simulate_keystrokes("j");
        settle(cx);
        settle(cx);
        let loaded = |page, number: u64| (page, format!("o/r/issues/{number}"), Load::Fresh);
        assert_eq!(*log.borrow(), [loaded(1, 8), loaded(2, 7)]);
        // The spare reports for its todo, and a new spare is ready.
        reports.borrow()[1](web::Event::Finished);
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| assert!(sumi.pages.is_painted(7)));
        assert_eq!(reports.borrow().len(), 3);
    }

    #[gpui_kit::test]
    fn a_page_is_loaded_again_once_the_todo_has_changed(cx: &mut TestAppContext) {
        let dates = Arc::new(Mutex::new(["1", "1"]));
        let current = dates.clone();
        let fetch: Fetch = Arc::new(move |_| Ok(dated_issues(*current.lock().unwrap())));
        let (sumi, cx) = open_with(fetch, cx);
        let (log, reports) = fake_pages(&sumi, cx);
        cx.run_until_parked();
        cx.simulate_keystrokes("escape 2");
        settle(cx);
        let reload = |cx: &mut VisualTestContext| {
            sumi.update(cx, |sumi, cx| sumi.reload(cx));
            settle(cx);
        };
        let finish = |cx: &mut VisualTestContext| {
            reports.borrow()[0](ready(8, "a · Issue #8 · o/r", true));
            reports.borrow()[0](web::Event::Finished);
            cx.run_until_parked();
        };
        finish(cx);
        sumi.read_with(cx, |sumi, _| assert!(sumi.pages.is_saved(8, "1")));

        reload(cx);
        assert_eq!(log.borrow().len(), 1);
        *dates.lock().unwrap() = ["2", "1"];
        reload(cx);
        assert_eq!(log.borrow().len(), 2);
        assert_eq!(log.borrow()[1].2, Load::Fresh);
        finish(cx);

        // Something may be half written in a page that has the keyboard.
        cx.simulate_keystrokes("enter");
        *dates.lock().unwrap() = ["3", "1"];
        reload(cx);
        assert_eq!(log.borrow().len(), 2);

        // Changing it from the list makes the page outdated right away.
        cx.simulate_keystrokes("escape m");
        settle(cx);
        sumi.read_with(cx, |sumi, _| assert!(!sumi.pages.is_saved(8, "2")));
    }

    #[gpui_kit::test]
    fn a_page_saved_earlier_is_used_after_a_restart(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!("sumi-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("pages.json"), r#"{"8": "1", "7": "0"}"#).unwrap();
        let create: Create = Arc::new(|_, _| Err(not_sent()));
        let (sumi, cx) = open_full(
            Arc::new(|_| Ok(dated_issues(["1", "1"]))),
            Arc::new(|_, _, _| Ok(())),
            create,
            Some(dir.clone()),
            cx,
        );
        let (log, _) = fake_pages(&sumi, cx);
        cx.run_until_parked();
        cx.simulate_keystrokes("escape 2");
        settle(cx);
        cx.simulate_keystrokes("j");
        settle(cx);

        let how: Vec<_> = log.borrow().iter().map(|(_, _, how)| *how).collect();
        assert_eq!(how, [Load::Saved, Load::Fresh]);
        std::fs::remove_dir_all(dir).ok();
    }

    #[gpui_kit::test]
    fn a_hidden_page_leads_to_the_login_and_is_not_saved(cx: &mut TestAppContext) {
        let (sumi, cx) = open_with(Arc::new(|_| Ok(dated_issues(["1", "1"]))), cx);
        let (log, reports) = fake_pages(&sumi, cx);
        cx.run_until_parked();
        cx.simulate_keystrokes("escape 2");
        settle(cx);

        reports.borrow()[0](ready(8, "Page not found · GitHub", false));
        cx.run_until_parked();
        let login = "login?return_to=https://github.com/o/r/issues/8";
        assert_eq!(log.borrow()[1].1, login);
        sumi.read_with(cx, |sumi, _| assert!(!sumi.pages.is_saved(8, "1")));

        reports.borrow()[0](ready(8, "a · Issue #8 · o/r", true));
        cx.run_until_parked();
        sumi.read_with(cx, |sumi, _| assert!(sumi.pages.is_saved(8, "1")));
    }

    struct Prefetching {
        sumi: Entity<Sumi>,
        log: PageLog,
        reports: Reports,
    }

    impl Prefetching {
        /// Everything opened to be shown fails, so that only prefetching is left.
        fn start(issues: Vec<Issue>, cx: &mut TestAppContext) -> (Self, &mut VisualTestContext) {
            let (sumi, cx) = open_with(Arc::new(move |_| Ok(issues.clone())), cx);
            let (log, reports) = (PageLog::default(), Reports::default());
            let (pages, all) = (log.clone(), reports.clone());
            sumi.update(cx, |sumi, _| {
                sumi.backend.open_page = Rc::new(move |report, purpose, cx| {
                    if purpose == Purpose::Show {
                        return Err("失敗".into());
                    }
                    all.borrow_mut().push(report);
                    let number = all.borrow().len() as u64;
                    let focus = cx.update(|_, cx| cx.focus_handle()).unwrap();
                    Ok(Rc::new(FakePage {
                        number,
                        log: pages.clone(),
                        url: RefCell::default(),
                        focus,
                    }))
                });
            });
            // The first load was over before the pages could be replaced.
            sumi.update(cx, |sumi, cx| sumi.reload(cx));
            cx.run_until_parked();
            (Self { sumi, log, reports }, cx)
        }

        fn finish(&self, worker: usize, number: u64, cx: &mut VisualTestContext) {
            let title = format!("a · Issue #{number} · o/r");
            self.reports.borrow()[worker](web::Event::Finished);
            self.reports.borrow()[worker](ready(number, &title, true));
            cx.run_until_parked();
        }

        fn progress(&self, cx: &mut VisualTestContext) -> Option<(usize, usize)> {
            self.sumi
                .read_with(cx, |sumi, _| sumi.pages.prefetch.progress())
        }
    }

    fn many_issues(count: u64) -> Vec<Issue> {
        let issue = |number| {
            serde_json::json!({
                "number": number, "title": "a", "state": "open", "labels": [], "updated_at": "1"
            })
        };
        let issues: Vec<_> = (1..=count).map(issue).collect();
        serde_json::from_value(issues.into()).unwrap()
    }

    #[gpui_kit::test]
    fn pages_are_prefetched_four_at_a_time(cx: &mut TestAppContext) {
        let (test, cx) = Prefetching::start(many_issues(6), cx);
        assert_eq!(test.log.borrow().len(), 4);
        assert_eq!(test.progress(cx), Some((0, 6)));

        test.finish(1, 2, cx);
        assert_eq!(test.log.borrow()[4].1, "o/r/issues/5");
        assert_eq!(test.progress(cx), Some((1, 6)));
        test.sumi
            .read_with(cx, |sumi, _| assert!(sumi.pages.is_saved(2, "1")));

        // A page that never finishes does not hold up the rest.
        for (worker, number) in [(0, 1), (1, 5), (2, 3)] {
            test.finish(worker, number, cx);
        }
        assert_eq!(test.progress(cx), Some((4, 6)));
        test.finish(0, 6, cx);
        cx.executor().advance_clock(Duration::from_secs(21));
        cx.run_until_parked();
        assert_eq!(test.progress(cx), None);

        // The next reload fetches only what is missing.
        let before = test.log.borrow().len();
        test.sumi.update(cx, |sumi, cx| sumi.reload(cx));
        cx.run_until_parked();
        assert_eq!(test.log.borrow().len(), before + 1);
        assert_eq!(test.log.borrow()[before].1, "o/r/issues/4");
    }

    #[gpui_kit::test]
    fn prefetching_can_be_turned_off(cx: &mut TestAppContext) {
        let (test, cx) = Prefetching::start(many_issues(6), cx);
        cx.simulate_keystrokes(SETTINGS_KEY);
        cx.simulate_keystrokes("down down down right");
        assert_eq!(test.progress(cx), None);
        test.sumi.update(cx, |sumi, cx| sumi.reload(cx));
        cx.run_until_parked();
        assert_eq!(test.progress(cx), None);

        cx.simulate_keystrokes("left escape");
        cx.run_until_parked();
        assert_eq!(test.progress(cx), Some((0, 6)));
    }

    #[gpui_kit::test]
    fn the_settings_cache_every_page_again_on_request(cx: &mut TestAppContext) {
        let (test, cx) = Prefetching::start(many_issues(2), cx);
        test.finish(0, 1, cx);
        test.finish(1, 2, cx);
        assert_eq!(test.progress(cx), None);
        let before = test.log.borrow().len();

        // Unchanged pages are read again, starting at once.
        cx.simulate_keystrokes(SETTINGS_KEY);
        cx.simulate_keystrokes("down down down enter");
        cx.run_until_parked();
        assert_eq!(test.progress(cx), Some((0, 2)));
        assert_eq!(test.log.borrow().len(), before + 2);
        test.sumi
            .read_with(cx, |sumi, _| assert!(!sumi.pages.is_saved(2, "1")));
    }

    #[gpui_kit::test]
    fn prefetching_stops_without_a_login_or_a_network(cx: &mut TestAppContext) {
        let (test, cx) = Prefetching::start(many_issues(6), cx);
        test.reports.borrow()[0](ready(1, "Page not found · GitHub", false));
        cx.run_until_parked();
        assert_eq!(test.progress(cx), None);
        assert_eq!(test.log.borrow().len(), 4);

        // It goes on once the visible page is logged in.
        cx.update(|window, cx| {
            test.sumi
                .update(cx, |sumi, cx| sumi.resume_prefetch(window, cx));
        });
        cx.run_until_parked();
        assert_eq!(test.log.borrow().len(), 8);

        test.reports.borrow()[4](web::Event::Failed);
        cx.run_until_parked();
        assert_eq!(test.progress(cx), None);
    }
}
