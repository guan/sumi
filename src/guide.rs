//! The screen that walks through logging in, shown instead of the list until it can be read.

use std::{sync::Arc, time::Duration};

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    input::Input,
};
use gpui_kit::{
    App, ClipboardItem, Context, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};

use crate::{
    Sumi,
    auth::{self, DeviceCode, Poll, Source},
    github::{self, LoadError},
    palette::Palette,
    render_hint,
    settings::{SETTINGS_IN_GUIDE, Setting, dp},
};

pub const GUIDE_CONTEXT: &str = "Guide";
pub const CHOOSE_CONTEXT: &str = "ChooseRepo";
const NEW_REPO: &str = "https://github.com/new?name=todos&visibility=private";
const CHANGE_KEYS: &str = if cfg!(target_os = "macos") {
    "⌘,"
} else {
    "Ctrl+,"
};
const GH_LOGIN: &str = "gh auth login";
const GH_SITE: &str = "https://cli.github.com";

gpui_kit::actions!(guide, [Proceed, Back, NextRepo, PreviousRepo, ChangeRepo]);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Guide {
    Start,
    /// Asking GitHub for a code.
    Starting,
    /// The user is entering this code on GitHub.
    Waiting(SharedString),
    /// Logged in. Reading the list for the first time.
    Checking,
    /// Choosing the repository that holds the todos.
    Choose,
    /// Not about logging in, but it covers the list in the same way.
    Settings,
    /// Logged in, but the repository cannot be seen.
    NoAccess(Source),
    /// The OS did not let us read the saved login.
    Locked,
}

/// The browser login. Replaced in tests.
#[derive(Clone)]
pub struct Login {
    pub available: bool,
    pub begin: Arc<dyn Fn() -> Result<DeviceCode, String> + Send + Sync>,
    pub poll: Arc<dyn Fn(&DeviceCode) -> Poll + Send + Sync>,
    pub forget: Arc<dyn Fn() + Send + Sync>,
    /// The login in use, as far as known without asking anyone.
    pub source: Arc<dyn Fn() -> Option<Source> + Send + Sync>,
    /// The account of the login in use, asking GitHub. `None` if unknown.
    pub account: Arc<dyn Fn() -> Option<String> + Send + Sync>,
}

impl Login {
    pub fn github() -> Self {
        Self {
            available: auth::browser_login_available(),
            begin: Arc::new(auth::begin_login),
            poll: Arc::new(auth::poll_login),
            forget: Arc::new(auth::forget_login),
            source: Arc::new(auth::source),
            account: Arc::new(github::account),
        }
    }
}

impl Sumi {
    /// Lists the repositories to choose from in the background.
    pub fn load_repos(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        cx.notify();

        let opened = self.opened;
        let repos = self.backend.repos.clone();
        let result = cx.background_executor().spawn(async move { repos() });
        cx.spawn(async move |this, cx| {
            let result = result.await;
            this.update(cx, |this, cx| {
                if this.opened != opened {
                    return;
                }
                this.loading = false;
                match result {
                    Ok((repos, source)) => {
                        this.repos = repos;
                        this.repos_source = Some(source);
                        this.error = None;
                        if this.blocked == Some(Guide::Locked) {
                            this.blocked = None;
                        }
                        if !this.logging_in() {
                            this.show_choices();
                        }
                    }
                    Err(LoadError::Failed(error)) => {
                        // A name can still be typed in.
                        if !this.logging_in() {
                            this.show_choices();
                            this.error = Some(error.into());
                        }
                    }
                    Err(error) => this.cannot_load(error),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn show_choices(&mut self) {
        if self.guide == Some(Guide::Settings) {
            self.before_settings = Some(Guide::Choose);
        } else {
            self.guide = Some(Guide::Choose);
        }
    }

    pub fn logging_in(&self) -> bool {
        matches!(self.guide, Some(Guide::Starting | Guide::Waiting(_)))
    }

    pub fn change_repo(&mut self, _: &ChangeRepo, window: &mut Window, cx: &mut Context<Self>) {
        if self.logging_in() {
            return;
        }
        if self.backend.pinned {
            self.error = Some(tr!("error.repo_pinned").into());
            cx.notify();
            return;
        }
        self.commit_title(window, cx);
        self.guide = Some(Guide::Choose);
        self.error = None;
        self.choice = 0;
        self.repo_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.load_repos(cx);
        cx.notify();
    }

    /// The repositories matching what is typed. A full name that is not listed is offered as is,
    /// without knowing whether it is private.
    fn candidates(&self, cx: &App) -> Vec<(String, Option<bool>)> {
        let typed = self.repo_input.read(cx).value().trim().to_string();
        let query = typed.to_lowercase();
        let mut found: Vec<_> = self
            .repos
            .iter()
            .filter(|repo| repo.full_name.to_lowercase().contains(&query))
            .map(|repo| (repo.full_name.clone(), Some(repo.private)))
            .collect();
        let listed = found.iter().any(|(name, _)| name.to_lowercase() == query);
        if !listed && let Some(name) = github::parse_repo(&typed) {
            found.push((name, None));
        }
        found
    }

    pub fn next_repo(&mut self, _: &NextRepo, _: &mut Window, cx: &mut Context<Self>) {
        self.highlight(self.choice + 1, cx);
    }

    pub fn previous_repo(&mut self, _: &PreviousRepo, _: &mut Window, cx: &mut Context<Self>) {
        self.highlight(self.choice.saturating_sub(1), cx);
    }

    pub fn highlight(&mut self, choice: usize, cx: &mut Context<Self>) {
        self.choice = choice.min(self.candidates(cx).len().saturating_sub(1));
        self.repos_scroll.scroll_to_item(self.choice);
        cx.notify();
    }

    pub fn is_sending(&self) -> bool {
        let changing = |change: &crate::Change| change.sending || change.sealing;
        self.drafts.iter().any(|draft| draft.sending) || self.changes.values().any(changing)
    }

    pub fn choose(&mut self, cx: &mut Context<Self>) {
        if self.guide != Some(Guide::Choose) {
            return;
        }
        let Some((repo, _)) = self.candidates(cx).into_iter().nth(self.choice) else {
            return;
        };
        cx.notify();
        // Results that arrive later would be mixed into the other repository.
        if self.is_sending() {
            self.error = Some(tr!("error.still_sending").into());
            return;
        }
        let saved = (self.backend.remember)(&repo);
        self.backend.dir = (self.backend.dir_for)(&repo);
        self.backend.repo = Some(repo);
        self.open_repo();
        if let Err(error) = saved {
            self.startup_error = Some(error.into());
        }
        self.guide = self.issues.is_none().then_some(Guide::Checking);
        self.reload(cx);
    }

    /// The list cannot be read until the user does something about it.
    pub fn block(&mut self, guide: Guide) {
        // A cached list is still useful, so do not cover it uninvited.
        let covering = self.issues.is_none() || self.guide.is_some();
        // A reload from before this login says nothing about it.
        if covering && !self.logging_in() {
            self.guide = Some(guide.clone());
        }
        self.blocked = Some(guide);
    }

    pub fn show_blocked(&mut self, cx: &mut Context<Self>) {
        self.guide = self.blocked.clone();
        self.error = None;
        cx.notify();
    }

    /// The user may have logged in or given access in another app.
    pub fn check_again(&mut self, cx: &mut Context<Self>) {
        match self.guide {
            Some(Guide::Start) if self.preferences.logged_out => {}
            Some(Guide::Start | Guide::NoAccess(_)) => self.reload(cx),
            // A repository may have been created or added on GitHub.
            Some(Guide::Choose) => self.load_repos(cx),
            // Trying again can make macOS ask for permission, and closing that question brings the
            // user back here. It would never stop asking, so wait for the user to try again.
            Some(Guide::Locked) => {}
            _ => {}
        }
    }

    pub fn guide_proceed(&mut self, _: &Proceed, window: &mut Window, cx: &mut Context<Self>) {
        match &self.guide {
            Some(Guide::Settings) => self.proceed_in_settings(window, cx),
            Some(Guide::Start) if self.backend.login.available => self.start_login(window, cx),
            Some(Guide::Waiting(_)) => cx.open_url(&auth::device_url()),
            Some(Guide::NoAccess(Source::Browser)) => cx.open_url(&auth::install_url()),
            Some(Guide::Locked) => self.reload(cx),
            _ => self.check_now(window, cx),
        }
    }

    /// Asked for by the user, so any login will do, even after logging out.
    fn check_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.change_preferences(window, cx, |preferences| preferences.logged_out = false);
        self.check_again(cx);
    }

    pub fn guide_back(&mut self, _: &Back, _: &mut Window, cx: &mut Context<Self>) {
        match self.guide {
            Some(Guide::Settings) => self.close_settings(),
            Some(Guide::Starting | Guide::Waiting(_)) => {
                self.login_task = None;
                self.guide = self.before_login();
                self.switching = false;
            }
            Some(Guide::Start | Guide::NoAccess(_) | Guide::Locked | Guide::Choose)
                if self.issues.is_some() =>
            {
                self.guide = None;
                self.error = None;
            }
            Some(Guide::Choose) if self.blocked.is_some() => {
                self.guide = self.blocked.clone();
                self.error = None;
            }
            _ => return,
        }
        cx.notify();
    }

    /// Giving up on another account returns to the list of the current one.
    fn before_login(&self) -> Option<Guide> {
        let usable = self.switching && self.blocked.is_none() && self.issues.is_some();
        (!usable).then_some(Guide::Start)
    }

    pub fn forget_login(&self, cx: &mut Context<Self>) {
        let forget = self.backend.login.forget.clone();
        cx.background_executor()
            .spawn(async move { forget() })
            .detach();
    }

    fn log_in_again(&mut self, cx: &mut Context<Self>) {
        self.forget_login(cx);
        self.guide = Some(Guide::Start);
        self.error = None;
        cx.notify();
    }

    pub fn start_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.guide = Some(Guide::Starting);
        self.error = None;
        cx.notify();

        let login = self.backend.login.clone();
        let switching = self.switching;
        // Replacing or clearing the task stops polling.
        self.login_task = Some(cx.spawn_in(window, async move |this, cx| {
            // Logging in again to the same account keeps the page's login and the saved lists.
            let before = if switching {
                let account = login.account.clone();
                cx.background_executor()
                    .spawn(async move { account() })
                    .await
            } else {
                None
            };
            let begin = login.begin.clone();
            let code = cx.background_executor().spawn(async move { begin() }).await;
            let code = match code {
                Ok(code) => code,
                Err(error) => {
                    this.update(cx, |this, cx| this.login_failed(error, cx))
                        .ok();
                    return;
                }
            };
            let user_code = SharedString::from(code.user_code.clone());
            this.update(cx, |this, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(user_code.to_string()));
                cx.open_url(&auth::device_url());
                this.guide = Some(Guide::Waiting(user_code));
                cx.notify();
            })
            .ok();

            let mut interval = code.interval;
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(interval))
                    .await;
                let (poll, code) = (login.poll.clone(), code.clone());
                let poll = cx
                    .background_executor()
                    .spawn(async move { poll(&code) })
                    .await;
                match poll {
                    Poll::Pending => {}
                    Poll::SlowDown(seconds) => interval = seconds,
                    Poll::Done => {
                        let after = if switching {
                            let account = login.account.clone();
                            cx.background_executor()
                                .spawn(async move { account() })
                                .await
                        } else {
                            None
                        };
                        let same = before.is_some_and(|before| {
                            after.is_some_and(|after| before.eq_ignore_ascii_case(&after))
                        });
                        this.update_in(cx, |this, window, cx| {
                            if std::mem::take(&mut this.switching) && !same {
                                this.forget_data(cx);
                            }
                            this.change_preferences(window, cx, |preferences| {
                                preferences.logged_out = false;
                            });
                            this.guide = Some(Guide::Checking);
                            this.reload(cx);
                        })
                        .ok();
                        return;
                    }
                    Poll::Failed(error) => {
                        this.update(cx, |this, cx| this.login_failed(error, cx))
                            .ok();
                        return;
                    }
                }
            }
        }));
    }

    fn login_failed(&mut self, error: String, cx: &mut Context<Self>) {
        self.guide = self.before_login();
        self.switching = false;
        self.error = Some(error.into());
        cx.notify();
    }

    pub fn render_guide(
        &self,
        guide: &Guide,
        colors: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let repo = self.backend.repo.as_deref();
        let browser = self.backend.login.available;
        let title = |text: String| {
            div()
                .text_size(dp(20.))
                .line_height(dp(28.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(text)
        };
        let muted = |text: String| div().text_color(colors.muted).child(text);
        // Wide windows are for the page next to the list. This stays narrow enough to read.
        let page = div()
            .v_flex()
            .items_start()
            .gap_3()
            .w_full()
            .max_w(dp(560.));

        let page = match guide {
            Guide::Start => page
                .child(title(tr!("guide.start.title")))
                .child(muted(match repo {
                    Some(repo) => tr!("guide.start.body_repo", repo = repo),
                    None => tr!("guide.start.body"),
                }))
                .when(browser, |page| {
                    page.child(
                        Button::new("browser-login")
                            .primary()
                            .large()
                            .mt_2()
                            .label(tr!("guide.browser_login"))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.start_login(window, cx)),
                            ),
                    )
                })
                .child(self.render_gh(browser, colors, cx)),
            Guide::Starting => page
                .child(title(tr!("guide.starting.title")))
                .child(muted(tr!("guide.starting.body"))),
            Guide::Waiting(code) => page
                .child(title(tr!("guide.waiting.title")))
                .child(muted(tr!("guide.waiting.body")))
                .child(
                    div()
                        .my_2()
                        .px_5()
                        .py_3()
                        .rounded(px(8.))
                        .bg(colors.selection)
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_size(dp(26.))
                        .line_height(dp(34.))
                        .child(code.clone()),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            Button::new("open-github")
                                .primary()
                                .label(tr!("guide.reopen_page"))
                                .on_click(|_, _, cx| cx.open_url(&auth::device_url())),
                        )
                        .child({
                            let code = code.to_string();
                            Button::new("copy-code")
                                .outline()
                                .label(tr!("guide.copy_code"))
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(code.clone()))
                                })
                        }),
                )
                .child(muted(tr!("guide.waiting.next"))),
            Guide::Checking => page
                .child(title(tr!("guide.checking.title")))
                .child(muted(tr!("guide.checking.body"))),
            Guide::Choose => page
                .child(title(tr!("choose.title")))
                .child(self.render_choices(colors, cx)),
            Guide::Settings => page.child(self.render_settings(colors, cx)),
            Guide::NoAccess(Source::Browser) => page
                .child(title(tr!("guide.access.title")))
                .child(muted(match repo {
                    Some(repo) => tr!("guide.access.body_repo", repo = repo),
                    None => tr!("guide.access.body"),
                }))
                .child(
                    Button::new("give-access")
                        .primary()
                        .large()
                        .mt_2()
                        .label(tr!("guide.give_access"))
                        .on_click(|_, _, cx| cx.open_url(&auth::install_url())),
                )
                .child(muted(tr!("guide.access.next")))
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .ml(dp(-8.))
                        .children(self.other_repo_button(cx))
                        .child(
                            Button::new("check-again")
                                .ghost()
                                .small()
                                .label(tr!("guide.check_again"))
                                .loading(self.loading)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.check_now(window, cx)),
                                ),
                        )
                        .child(
                            Button::new("log-in-again")
                                .ghost()
                                .small()
                                .label(tr!("guide.other_account"))
                                .on_click(cx.listener(|this, _, _, cx| this.log_in_again(cx))),
                        ),
                ),
            Guide::Locked => page
                .child(title(tr!("guide.locked.title")))
                .child(muted(if cfg!(target_os = "macos") {
                    tr!("guide.locked.body_mac")
                } else {
                    tr!("guide.locked.body")
                }))
                .child(
                    Button::new("try-again")
                        .primary()
                        .large()
                        .mt_2()
                        .label(tr!("guide.try_again"))
                        .loading(self.loading)
                        .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                )
                .child(muted(tr!("guide.locked.other")))
                .child(
                    div().ml(dp(-8.)).child(
                        Button::new("log-in-again")
                            .ghost()
                            .small()
                            .label(tr!("guide.login_again"))
                            .disabled(self.loading)
                            .on_click(cx.listener(|this, _, _, cx| this.log_in_again(cx))),
                    ),
                ),
            Guide::NoAccess(_) => page
                .child(title(tr!("guide.missing.title")))
                .child(muted(tr!(
                    "guide.missing.body",
                    repo = repo.unwrap_or_default()
                )))
                .child(
                    Button::new("check-again")
                        .primary()
                        .mt_2()
                        .label(tr!("guide.check_again"))
                        .loading(self.loading)
                        .on_click(cx.listener(|this, _, window, cx| this.check_now(window, cx))),
                )
                .children(self.other_repo_button(cx))
                .when(browser, |page| {
                    page.child(
                        Button::new("browser-login")
                            .ghost()
                            .small()
                            .label(tr!("guide.login_again"))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.start_login(window, cx)),
                            ),
                    )
                }),
        };

        div()
            .key_context(if *guide == Guide::Settings {
                SETTINGS_IN_GUIDE
            } else {
                GUIDE_CONTEXT
            })
            .track_focus(&self.guide_focus)
            .on_action(cx.listener(Self::guide_proceed))
            .on_action(cx.listener(Self::guide_back))
            .on_action(cx.listener(Self::change_repo))
            .on_action(cx.listener(Self::open_settings))
            .on_action(cx.listener(Self::next_setting))
            .on_action(cx.listener(Self::previous_setting))
            .on_action(cx.listener(Self::next_value))
            .on_action(cx.listener(Self::previous_value))
            .v_flex()
            .size_full()
            .bg(colors.background)
            .text_color(colors.text)
            .text_size(dp(14.))
            .line_height(dp(22.))
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_h_0()
                    .justify_center()
                    .items_center()
                    .px(dp(40.))
                    .gap_4()
                    .child(page)
                    .children(
                        [&self.startup_error, &self.error]
                            .into_iter()
                            .flatten()
                            .cloned()
                            .map(|error| {
                                div()
                                    .w_full()
                                    .max_w(dp(560.))
                                    .text_size(dp(13.))
                                    .text_color(colors.vermilion)
                                    .child(error)
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_4()
                    .px(dp(20.))
                    .py_2()
                    .border_t_1()
                    .border_color(colors.line)
                    .text_size(dp(12.))
                    .line_height(dp(20.))
                    .text_color(colors.muted)
                    .children(
                        self.guide_hints(guide)
                            .into_iter()
                            .map(|(keys, label)| render_hint(keys, label, colors)),
                    ),
            )
    }

    fn other_repo_button(&self, cx: &mut Context<Self>) -> Option<Button> {
        (!self.backend.pinned && self.backend.repo.is_some()).then(|| {
            Button::new("other-repo")
                .ghost()
                .small()
                .label(tr!("guide.other_repo"))
                .on_click(
                    cx.listener(|this, _, window, cx| this.change_repo(&ChangeRepo, window, cx)),
                )
        })
    }

    fn render_choices(&self, colors: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let candidates = self.candidates(cx);
        let public = candidates
            .get(self.choice)
            .is_some_and(|(_, private)| *private == Some(false));
        let empty = candidates.is_empty().then(|| {
            div()
                .px(dp(10.))
                .py(dp(7.))
                .text_color(colors.muted)
                .child(if self.loading {
                    tr!("list.loading")
                } else {
                    tr!("choose.none")
                })
        });
        let rows: Vec<_> = candidates
            .into_iter()
            .enumerate()
            .map(|(index, (name, private))| {
                div()
                    .id(("repo", index))
                    .flex()
                    .gap_3()
                    .px(dp(10.))
                    .py(dp(6.))
                    .rounded(px(6.))
                    .when(index == self.choice, |row| row.bg(colors.selection))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(name),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(dp(12.))
                            .text_color(colors.muted)
                            .child(match private {
                                Some(true) => tr!("choose.private"),
                                Some(false) => tr!("choose.public"),
                                None => tr!("choose.typed"),
                            }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.choice = index;
                        this.choose(cx);
                    }))
            })
            .collect();

        div()
            .v_flex()
            .w_full()
            .gap_2()
            .child(
                div()
                    .text_color(colors.muted)
                    .child(tr!("choose.body", keys = CHANGE_KEYS)),
            )
            .child(
                div()
                    .key_context(CHOOSE_CONTEXT)
                    .on_action(cx.listener(Self::next_repo))
                    .on_action(cx.listener(Self::previous_repo))
                    .border_b_1()
                    .border_color(colors.line)
                    .child(Input::new(&self.repo_input).appearance(false)),
            )
            .child(
                div()
                    .id("repos")
                    .v_flex()
                    .h(dp(238.))
                    .overflow_y_scroll()
                    .track_scroll(&self.repos_scroll)
                    .children(empty)
                    .children(rows),
            )
            .child(
                div()
                    .min_h(dp(22.))
                    .text_size(dp(13.))
                    .text_color(colors.vermilion)
                    .when(public, |note| note.child(tr!("choose.public_warning"))),
            )
            .child(
                div()
                    .flex()
                    .gap_1()
                    .ml(dp(-8.))
                    .child(
                        Button::new("new-repo")
                            .ghost()
                            .small()
                            .label(tr!("choose.create"))
                            .on_click(|_, _, cx| cx.open_url(NEW_REPO)),
                    )
                    .when(self.repos_source == Some(Source::Browser), |buttons| {
                        buttons.child(
                            Button::new("add-repo")
                                .ghost()
                                .small()
                                .label(tr!("choose.add"))
                                .on_click(|_, _, cx| cx.open_url(&auth::install_url())),
                        )
                    }),
            )
    }

    fn render_gh(
        &self,
        browser: bool,
        colors: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let lead = if browser {
            tr!("guide.gh.also")
        } else {
            tr!("guide.gh.only")
        };
        div()
            .v_flex()
            .items_start()
            .gap_2()
            .w_full()
            .when(browser, |gh| {
                gh.mt_3().pt_4().border_t_1().border_color(colors.line)
            })
            .child(div().text_color(colors.muted).child(lead))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl_3()
                    .pr_1()
                    .py_1()
                    .rounded(px(6.))
                    .bg(colors.selection)
                    .child(
                        div()
                            .font_family(cx.theme().mono_font_family.clone())
                            .child(GH_LOGIN),
                    )
                    .child(
                        Button::new("copy-gh")
                            .ghost()
                            .small()
                            .label(tr!("guide.gh.copy"))
                            .on_click(|_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(GH_LOGIN.into()))
                            }),
                    ),
            )
            .child(
                div()
                    .text_color(colors.muted)
                    .child(if self.preferences.logged_out {
                        tr!("guide.gh.next_logged_out")
                    } else {
                        tr!("guide.gh.next")
                    }),
            )
            .child(
                div()
                    .flex()
                    .gap_1()
                    // Line the labels up with the text above.
                    .ml(dp(-8.))
                    .child(
                        Button::new("check-again")
                            .ghost()
                            .small()
                            .label(tr!("guide.check_again"))
                            .loading(self.loading)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.check_now(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("install-gh")
                            .ghost()
                            .small()
                            .label(tr!("guide.gh.install"))
                            .on_click(|_, _, cx| cx.open_url(GH_SITE)),
                    ),
            )
    }

    fn guide_hints(&self, guide: &Guide) -> Vec<(&'static str, String)> {
        let enter = match guide {
            Guide::Start if self.backend.login.available => Some(tr!("guide.browser_login")),
            Guide::Start => Some(tr!("guide.check_again")),
            Guide::Waiting(_) => Some(tr!("guide.reopen_page")),
            Guide::NoAccess(Source::Browser) => Some(tr!("guide.give_access")),
            Guide::NoAccess(_) => Some(tr!("guide.check_again")),
            Guide::Locked => Some(tr!("guide.try_again")),
            Guide::Choose => Some(tr!("hint.choose")),
            Guide::Settings => match self.setting {
                Setting::Repository => Some(tr!("settings.change")),
                Setting::Account => (!self.account_actions().is_empty()).then(|| tr!("hint.run")),
                Setting::Prefetch => {
                    (!self.preferences.no_prefetch).then(|| tr!("settings.refresh_cache"))
                }
                _ => None,
            },
            Guide::Starting | Guide::Checking => None,
        };
        let escape = match guide {
            Guide::Settings => Some(tr!("hint.close")),
            Guide::Starting | Guide::Waiting(_) => Some(tr!("hint.cancel")),
            Guide::Start | Guide::NoAccess(_) | Guide::Locked | Guide::Choose
                if self.issues.is_some() =>
            {
                Some(tr!("hint.to_list"))
            }
            Guide::Choose if self.blocked.is_some() => Some(tr!("hint.back")),
            _ => None,
        };
        let hint = |keys, label: Option<_>| label.map(|label| (keys, label));
        let arrows = matches!(guide, Guide::Choose | Guide::Settings).then(|| tr!("hint.select"));
        let sideways =
            (*guide == Guide::Settings && self.setting != Setting::Repository).then(|| {
                if self.setting == Setting::Account {
                    tr!("hint.select")
                } else {
                    tr!("settings.change")
                }
            });
        hint("↑ ↓", arrows)
            .into_iter()
            .chain(hint("← →", sideways))
            .chain(hint("enter", enter))
            .chain(hint("esc", escape))
            .collect()
    }
}
