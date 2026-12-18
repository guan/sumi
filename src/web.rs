//! The GitHub page of the selected todo, shown next to the list by the web view of the OS.
//!
//! The last few pages stay open, so going back to one is immediate. A page is loaded again only
//! if the todo has changed since, or when asked to.

#[cfg(target_os = "macos")]
#[path = "web/mac.rs"]
mod platform;
#[cfg(windows)]
#[path = "web/windows.rs"]
mod platform;
mod prefetch;

use std::{
    cell::Cell,
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

use gpui_kit::component::{
    Disableable as _, Icon, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
};
use gpui_kit::{
    AnyElement, App, AsyncWindowContext, Context, FocusHandle, InteractiveElement as _,
    IntoElement, ParentElement as _, Styled as _, Task, WeakEntity, Window, div,
    prelude::FluentBuilder as _, px,
};
use serde::Deserialize;

use crate::{
    AppIcon, RELOAD, Sumi, github,
    palette::Palette,
    settings::{Preferences, dp},
    storage,
};

pub use platform::forget;
pub use platform::open;
use prefetch::Prefetch;
pub use prefetch::SUPPORTED as PREFETCHES;

pub const PAGE_CONTEXT: &str = "Page";
const EXTERNAL: &str = "icons/external-link.svg";

/// Below this width there is only room for the list.
const MIN_WIDTH: f32 = 800.;
/// Each open page takes memory, so only the last few are kept.
const MAX_OPEN: usize = 5;
/// Moving through the list quickly does not load every page on the way.
const SETTLE_TIME: Duration = Duration::from_millis(200);
/// Where starting a web view takes long enough to notice. WebView2 also has no saved pages to show.
const SPARES: bool = cfg!(any(target_os = "macos", test));
/// So that starting the spare does not slow down the page being loaded.
const SPARE_DELAY: Duration = Duration::from_secs(1);

gpui_kit::actions!(web, [RefreshPage]);

/// Leaves only the issue itself on its page. Runs before anything is drawn. Other pages, such as
/// the login, keep their header. If GitHub renames these parts, they merely show up again.
const TRIM: &str = r#"(() => {
  if (location.host !== "github.com") return;
  const root = document.documentElement;
  const update = () => root.toggleAttribute(
    "data-sumi-issue", /^\/[^/]+\/[^/]+\/issues\/\d+\/?$/.test(location.pathname));
  const style = document.createElement("style");
  style.textContent = `
    [data-sumi-issue] :is(
      .js-header-wrapper, header.GlobalNav, header.AppHeader,
      #repository-container-header, footer.footer
    ) { display: none !important; }`;
  root.append(style);
  update();
  // GitHub changes pages without loading them anew, and the title changes with them.
  new MutationObserver(update).observe(root, { childList: true, subtree: true });
})();"#;

/// Tells the app what it cannot see from outside the page. Runs when the document is ready.
const SCRIPT: &str = r#"(() => {
  const post = (message) => {
    const text = JSON.stringify(message);
    if (window.ipc) window.ipc.postMessage(text);
    else window.webkit.messageHandlers.sumi.postMessage(text);
  };
  const ready = () => post({ ready: {
    url: location.href,
    title: document.title,
    signed_in: !!document.querySelector('meta[name="user-login"]')?.content,
  } });
  if (document.readyState === "loading") addEventListener("DOMContentLoaded", ready);
  else ready();
  // Links out of GitHub belong in the real browser.
  addEventListener("click", (event) => {
    const link = event.target.closest?.("a[href]");
    if (!link || event.defaultPrevented || event.button !== 0) return;
    if (location.host === "github.com" && link.host !== location.host && /^https?:$/.test(link.protocol)) {
      event.preventDefault();
      post({ open: link.href });
    }
  });
  // Whether something is written that was not sent yet.
  const fields = new Set();
  let timer;
  const check = () => {
    for (const field of fields) if (!field.isConnected || !field.value.trim()) fields.delete(field);
    if (fields.size) return;
    clearInterval(timer);
    timer = undefined;
    post({ writing: false });
  };
  addEventListener("input", (event) => {
    if (!event.target.matches?.("textarea, main input")) return;
    fields.add(event.target);
    if (timer) return;
    post({ writing: true });
    // Sending empties or removes the field without an event.
    timer = setInterval(check, 1000);
  }, true);
  // Only the web view on Windows needs these two: it keeps the keyboard to itself.
  if (window.ipc) {
    addEventListener("focus", () => post("focused"));
    if (document.hasFocus()) post("focused");
    addEventListener("keydown", (event) => {
      if (event.key === "Escape" && !event.defaultPrevented && !event.isComposing) post("leave");
    });
  }
})();"#;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Message {
    Ready {
        url: String,
        title: String,
        signed_in: bool,
    },
    Open(String),
    Writing(bool),
    Focused,
    Leave,
}

#[derive(Debug)]
pub enum Event {
    Started,
    Finished,
    /// WebView2 shows what went wrong in the page itself.
    #[cfg_attr(windows, allow(dead_code))]
    Failed,
    /// From `SCRIPT`.
    Message(String),
    /// The page wants another window for this address.
    NewWindow(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Load {
    /// Use the copy on disk if there is one, however old. Windows asks GitHub first anyway.
    Saved,
    Fresh,
}

/// A web view. Replaced in tests.
pub trait Page {
    fn load(&self, url: &str, how: Load);
    /// Where the page is now, which the user may have changed by following links.
    fn url(&self) -> Option<String>;
    fn element(&self) -> AnyElement;
    fn focus_handle(&self, cx: &App) -> FocusHandle;
    fn apply(&self, preferences: &Preferences);
    /// Removes the login and everything else that web views kept.
    #[cfg(windows)]
    fn clear(&self);
    /// Called on every render, for web views that GPUI does not manage.
    fn sync(&self, _shown: bool, _focused: bool) {}
}

/// What a web view is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    Show,
    /// Only to fill the cache, so the scripts of the page do not run.
    Prefetch,
}

pub type Report = Rc<dyn Fn(Event)>;
pub type OpenPage =
    Rc<dyn Fn(Report, Purpose, &mut AsyncWindowContext) -> Result<Rc<dyn Page>, String>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Notice {
    /// The web view has its own login, separate from the one for the list.
    Login,
    Failed,
}

struct OpenedPage {
    number: u64,
    page: Rc<dyn Page>,
    /// `updated_at` of the issue when this was loaded.
    version: Option<String>,
    outdated: bool,
    loading: bool,
    /// Something in the page was written but not sent, so only the user may load it again.
    writing: bool,
    /// Something has been drawn. Until then the web view stays hidden, as it would show an empty
    /// dark area.
    painted: bool,
    notice: Option<Notice>,
}

#[derive(Default)]
pub struct Pages {
    /// The todo whose page is shown. It stays while typing a new todo.
    shown: Option<u64>,
    /// Most recently shown last.
    opened: Vec<OpenedPage>,
    /// Which version of each page the web view has on disk.
    saved: HashMap<u64, String>,
    dir: Option<PathBuf>,
    opening: Option<Task<()>>,
    failed: bool,
    /// The keyboard goes into the page as soon as it is open.
    entering: bool,
    /// Started ahead, for the next page to be shown.
    spare: Option<Showing>,
    making_spare: Option<Task<()>>,
    pub prefetch: Prefetch,
    /// The list was read again, so pages may be outdated.
    pub check: bool,
}

fn saved_path(dir: &Path) -> PathBuf {
    dir.join(storage::PAGES)
}

impl Pages {
    pub fn load(dir: Option<&Path>) -> Self {
        let saved = dir
            .and_then(|dir| std::fs::read(saved_path(dir)).ok())
            .and_then(|json| serde_json::from_slice(&json).ok())
            .unwrap_or_default();
        Self {
            saved,
            dir: dir.map(Into::into),
            ..Self::default()
        }
    }

    /// Every page is loaded from GitHub the next time, as if none was on disk.
    pub fn forget_saved(&mut self) {
        self.saved.clear();
        self.save();
    }

    /// Failures only mean loading the page from GitHub next time.
    fn save(&self) {
        if let Some(dir) = &self.dir {
            storage::write_json(&saved_path(dir), &self.saved).ok();
        }
    }

    fn get(&mut self, number: u64) -> Option<&mut OpenedPage> {
        self.opened.iter_mut().find(|page| page.number == number)
    }

    fn shown(&self) -> Option<&OpenedPage> {
        self.opened
            .iter()
            .find(|page| Some(page.number) == self.shown)
    }

    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.shown()
            .is_some_and(|opened| opened.page.focus_handle(cx).is_focused(window))
    }

    #[cfg(test)]
    pub fn is_saved(&self, number: u64, version: &str) -> bool {
        self.saved
            .get(&number)
            .is_some_and(|saved| saved == version)
    }

    #[cfg(test)]
    pub fn is_painted(&self, number: u64) -> bool {
        let mut opened = self.opened.iter();
        opened.any(|opened| opened.number == number && opened.painted)
    }

    pub fn any(&self) -> Option<Rc<dyn Page>> {
        self.opened.first().map(|opened| opened.page.clone())
    }

    pub fn apply(&self, preferences: &Preferences) {
        for opened in &self.opened {
            opened.page.apply(preferences);
        }
    }

    /// Web views that GPUI does not manage have to be hidden when nothing draws them.
    pub fn hide(&self) {
        for opened in &self.opened {
            opened.page.sync(false, false);
        }
    }
}

/// A web view for showing a page, and which todo it is for. Zero while it is spare.
struct Showing {
    page: Rc<dyn Page>,
    number: Rc<Cell<u64>>,
}

/// Not inside an update: on Windows this handles window messages while it waits.
fn open_for_showing(
    this: &WeakEntity<Sumi>,
    cx: &mut AsyncWindowContext,
) -> Result<Showing, String> {
    let open = this
        .update(cx, |this, _| this.backend.open_page.clone())
        .map_err(|error| error.to_string())?;
    let number = Rc::new(Cell::new(0));
    let target = number.clone();
    let report = reporter(this.clone(), cx, move |this, event, window, cx| {
        this.page_event(target.get(), event, window, cx);
    });
    let page = open(report, Purpose::Show, cx)?;
    Ok(Showing { page, number })
}

/// Whether this is the page of the issue itself, at any position in it.
fn is_at(url: &str, issue: &str) -> bool {
    let end = url.find(['?', '#']).unwrap_or(url.len());
    url[..end].eq_ignore_ascii_case(issue)
}

/// A page that returns to the issue after logging in. `issue` needs no escaping.
fn login_url(issue: &str) -> String {
    format!("https://github.com/login?return_to={issue}")
}

impl Sumi {
    pub fn has_room_for_page(window: &Window) -> bool {
        window.viewport_size().width >= px(MIN_WIDTH)
    }

    fn page_url(&self, number: u64) -> String {
        github::issue_url(self.backend.repo.as_deref().unwrap_or_default(), number)
    }

    fn version_of(&self, number: u64) -> Option<String> {
        let mut issues = self.issues.iter().flatten();
        issues.find(|i| i.number == number)?.updated_at.clone()
    }

    /// Shows the page of the selected todo, if it is not shown already.
    pub fn follow_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.selected_issue().map(|issue| issue.number);
        if self.pages.shown == selected {
            return;
        }
        self.pages.shown = selected;
        self.pages.opening = None;
        self.pages.failed = false;
        self.pages.entering = false;
        let Some(number) = selected else {
            return;
        };
        if let Some(index) = self.pages.opened.iter().position(|p| p.number == number) {
            let opened = self.pages.opened.remove(index);
            self.pages.opened.push(opened);
            return self.update_page(number);
        }
        let timer = cx.background_executor().timer(SETTLE_TIME);
        self.pages.opening = Some(cx.spawn_in(window, async move |this, cx| {
            timer.await;
            let spare = this
                .update(cx, |this, _| this.pages.spare.take())
                .ok()
                .flatten();
            let page = match spare {
                Some(spare) => Ok(spare),
                None => open_for_showing(&this, cx),
            };
            this.update_in(cx, |this, window, cx| {
                let page = page.map(|spare| {
                    spare.number.set(number);
                    spare.page
                });
                this.page_opened(number, page, window, cx);
                this.make_spare(window, cx);
            })
            .ok();
        }));
    }

    /// Starts the next web view early, as starting one takes longer than loading a saved page.
    fn make_spare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !SPARES || self.pages.spare.is_some() || self.pages.making_spare.is_some() {
            return;
        }
        let timer = cx.background_executor().timer(SPARE_DELAY);
        self.pages.making_spare = Some(cx.spawn_in(window, async move |this, cx| {
            timer.await;
            let spare = open_for_showing(&this, cx);
            this.update(cx, |this, _| {
                this.pages.making_spare = None;
                if let Ok(spare) = spare {
                    spare.page.apply(&this.preferences);
                    this.pages.spare = Some(spare);
                }
            })
            .ok();
        }));
    }

    fn page_opened(
        &mut self,
        number: u64,
        page: Result<Rc<dyn Page>, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let Ok(page) = page else {
            self.pages.failed = true;
            return;
        };
        page.apply(&self.preferences);
        if self.pages.opened.len() >= MAX_OPEN {
            let idle = self.pages.opened.iter().position(|page| !page.writing);
            self.pages.opened.remove(idle.unwrap_or(0));
        }
        self.pages.opened.push(OpenedPage {
            number,
            page,
            version: None,
            outdated: true,
            loading: false,
            writing: false,
            painted: false,
            notice: None,
        });
        self.load_page(number, Load::Saved);
        if self.pages.entering && self.list_focus.is_focused(window) {
            self.enter_page(window, cx);
        }
    }

    /// Loads the page again if the todo has changed, or if the user has wandered off.
    fn update_page(&mut self, number: u64) {
        let version = self.version_of(number);
        let issue = self.page_url(number);
        let Some(opened) = self
            .pages
            .get(number)
            .filter(|opened| !opened.loading && !opened.writing)
        else {
            return;
        };
        let here = opened.page.url().is_some_and(|url| is_at(&url, &issue));
        if !here || opened.outdated || opened.version != version {
            self.load_page(number, Load::Saved);
        }
    }

    /// Follows changes made elsewhere. Leaves the page alone while it has the keyboard, because
    /// something may be half written there.
    pub fn update_shown_page(&mut self, window: &Window, cx: &App) {
        if let Some(number) = self.pages.shown
            && !self.pages.is_focused(window, cx)
        {
            self.update_page(number);
        }
    }

    /// The todo was changed from the list, so its page shows the old state.
    pub fn page_outdated(&mut self, number: u64, window: &Window, cx: &App) {
        if self.pages.saved.remove(&number).is_some() {
            self.pages.save();
        }
        if let Some(opened) = self.pages.get(number) {
            opened.outdated = true;
            if self.pages.shown == Some(number) {
                self.update_shown_page(window, cx);
            }
        }
    }

    fn load_page(&mut self, number: u64, how: Load) {
        let version = self.version_of(number);
        let issue = self.page_url(number);
        let saved = version.is_some() && self.pages.saved.get(&number) == version.as_ref();
        let how = if saved { how } else { Load::Fresh };
        if let Some(opened) = self.pages.get(number) {
            opened.version = version;
            opened.outdated = false;
            opened.loading = true;
            opened.notice = None;
            opened.page.load(&issue, how);
        }
    }

    pub fn refresh_page(&mut self, _: &RefreshPage, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(number) = self.pages.shown {
            self.load_page(number, Load::Fresh);
            cx.notify();
        }
    }

    /// Moves the keyboard into the page, to scroll it or to write a comment.
    pub fn enter_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(opened) = self.pages.shown().filter(|opened| opened.painted) {
            let focus = opened.page.focus_handle(cx);
            window.focus(&focus, cx);
            cx.notify();
        } else {
            self.pages.entering = true;
        }
    }

    fn page_event(
        &mut self,
        number: u64,
        event: Event,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(opened) = self.pages.get(number) else {
            return;
        };
        let painted = opened.painted;
        if matches!(event, Event::Finished | Event::Failed | Event::Message(_)) {
            opened.painted = true;
        }
        if !painted
            && opened.painted
            && self.pages.shown == Some(number)
            && std::mem::take(&mut self.pages.entering)
            && self.list_focus.is_focused(window)
        {
            self.enter_page(window, cx);
        }
        let Some(opened) = self.pages.get(number) else {
            return;
        };
        match event {
            Event::Started => {
                opened.loading = true;
                opened.writing = false;
            }
            Event::Finished => opened.loading = false,
            Event::Failed => {
                opened.loading = false;
                opened.outdated = true;
                opened.notice = Some(Notice::Failed);
            }
            Event::NewWindow(url) => open_outside(&url, cx),
            Event::Message(text) => match serde_json::from_str(&text) {
                Ok(Message::Ready {
                    url,
                    title,
                    signed_in,
                }) => {
                    self.page_ready(number, &url, &title, signed_in);
                    if signed_in {
                        self.resume_prefetch(window, cx);
                    }
                }
                Ok(Message::Open(url)) => open_outside(&url, cx),
                Ok(Message::Writing(writing)) => {
                    opened.writing = writing;
                    // It may have missed a change in the meantime.
                    if self.pages.shown == Some(number) {
                        self.update_shown_page(window, cx);
                    }
                }
                Ok(Message::Focused) if self.pages.shown == Some(number) => {
                    self.enter_page(window, cx);
                }
                Ok(Message::Leave) if self.pages.is_focused(window, cx) => {
                    window.focus(&self.list_focus, cx);
                }
                _ => {}
            },
        }
        cx.notify();
    }

    /// The web view now has this version of the page on disk.
    fn remember_page(&mut self, number: u64, version: String) {
        let issues = self.issues.iter().flatten();
        let known: Vec<_> = issues.map(|issue| issue.number).collect();
        self.pages.saved.retain(|number, _| known.contains(number));
        self.pages.saved.insert(number, version);
        self.pages.save();
    }

    fn page_ready(&mut self, number: u64, url: &str, title: &str, signed_in: bool) {
        let issue = self.page_url(number);
        let Some(opened) = self.pages.get(number).filter(|_| is_at(url, &issue)) else {
            return;
        };
        // GitHub says "not found" for private repositories unless logged in.
        if title.contains(&format!("#{number}")) {
            opened.notice = None;
            let version = opened.version.clone().filter(|_| !opened.outdated);
            if let Some(version) = version {
                self.remember_page(number, version);
            }
        } else if !signed_in {
            opened.notice = Some(Notice::Login);
            opened.page.load(&login_url(&issue), Load::Fresh);
        }
    }

    pub fn render_page(
        &self,
        colors: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let focused = self.pages.is_focused(window, cx);
        for opened in &self.pages.opened {
            let shown = Some(opened.number) == self.pages.shown;
            let shown = shown && opened.painted;
            opened.page.sync(shown, shown && focused);
        }
        let shown = self.pages.shown();
        let loading = shown.is_some_and(|opened| opened.loading);
        let notice = shown.and_then(|opened| opened.notice);
        let placeholder = if self.pages.failed {
            tr!("page.unavailable")
        } else if self.pages.shown.is_some() {
            tr!("list.loading")
        } else {
            tr!("page.none")
        };
        div()
            .key_context(PAGE_CONTEXT)
            .on_action(cx.listener(Self::focus_list))
            .on_action(cx.listener(Self::refresh_page))
            .v_flex()
            .flex_1()
            .min_w_0()
            .border_l_1()
            .border_color(colors.line)
            .child(
                div()
                    .h_flex()
                    .gap(dp(2.))
                    .px_3()
                    .pt(dp(10.))
                    .pb(dp(6.))
                    .min_h(dp(44.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(dp(13.))
                            .children(notice.map(|notice| match notice {
                                Notice::Login => tr!("page.login"),
                                Notice::Failed => tr!("page.failed"),
                            }))
                            .when(notice == Some(Notice::Failed), |text| {
                                text.text_color(colors.vermilion)
                            }),
                    )
                    .when(shown.is_some(), |bar| {
                        let icon = |path| Icon::new(AppIcon(path)).text_color(colors.muted);
                        bar.child(
                            Button::new("refresh-page")
                                .ghost()
                                .small()
                                .icon(icon(RELOAD))
                                .tooltip(tr!("page.refresh"))
                                .loading(loading)
                                .disabled(loading)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.refresh_page(&RefreshPage, window, cx);
                                })),
                        )
                        .child(
                            Button::new("open-page")
                                .ghost()
                                .small()
                                .icon(icon(EXTERNAL))
                                .tooltip(tr!("page.open"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(number) = this.pages.shown {
                                        cx.open_url(&this.page_url(number));
                                    }
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .border_t_1()
                    .border_color(colors.line)
                    .map(|body| match shown {
                        Some(opened) if opened.painted => body.child(opened.page.element()),
                        _ => body
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(colors.muted)
                            .child(placeholder),
                    }),
            )
    }
}

/// Only web addresses: a page must not be able to open anything else on this computer.
fn open_outside(url: &str, cx: &App) {
    if url.starts_with("https://") || url.starts_with("http://") {
        cx.open_url(url);
    }
}

/// Passes on what happens in a page. Web views may report in the middle of an update, so this
/// always waits for it to end.
fn reporter(
    sumi: gpui_kit::WeakEntity<Sumi>,
    cx: &mut AsyncWindowContext,
    handle: impl Fn(&mut Sumi, Event, &mut Window, &mut Context<Sumi>) + 'static,
) -> Report {
    let cx = cx.clone();
    let handle = Rc::new(handle);
    Rc::new(move |event| {
        let sumi = sumi.clone();
        let handle = handle.clone();
        cx.spawn(async move |cx| {
            sumi.update_in(cx, |sumi, window, cx| handle(sumi, event, window, cx))
                .ok();
        })
        .detach();
    })
}
