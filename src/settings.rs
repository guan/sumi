//! The settings screen. Changes apply and are saved at once.

use std::sync::Arc;

use gpui_kit::component::{StyledExt as _, Theme, ThemeMode};
use gpui_kit::{
    App, Context, FontWeight, InteractiveElement as _, IntoElement, Menu, MenuItem, OsAction,
    ParentElement as _, Rems, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    Window, WindowAppearance, div, prelude::FluentBuilder as _, px, rems,
};
use serde::{Deserialize, Serialize};

use crate::{
    Quit, Sumi,
    auth::Source,
    guide::{ChangeRepo, Guide},
    language,
    palette::Palette,
    web,
};

pub const SETTINGS_CONTEXT: &str = "Settings";
/// The settings are shown as one of the guides.
pub const SETTINGS_IN_GUIDE: &str = "Guide Settings";

/// What the theme calls the font size, and one rem.
const STANDARD_SIZE: f32 = 16.;

pub type SavePreferences = Arc<dyn Fn(&Preferences) -> Result<(), String>>;

gpui_kit::actions!(
    settings,
    [
        OpenSettings,
        CheckForUpdates,
        NextSetting,
        PreviousSetting,
        NextValue,
        PreviousValue
    ]
);

/// Light or dark. `None` follows the OS.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    Light,
    Dark,
}

/// `None` is the standard size.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TextSize {
    Small,
    Large,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preferences {
    pub appearance: Option<Appearance>,
    /// `None` follows the OS.
    pub language: Option<String>,
    pub text_size: Option<TextSize>,
    pub no_prefetch: bool,
    /// Logged out in the settings, so other logins such as the GitHub CLI's are not used unasked.
    pub logged_out: bool,
}

impl Preferences {
    pub fn scale(&self) -> f32 {
        match self.text_size {
            Some(TextSize::Small) => 0.875,
            None => 1.,
            Some(TextSize::Large) => 1.125,
        }
    }
}

/// A length in the standard text size, which follows the text size in the settings.
pub fn dp(length: f32) -> Rems {
    rems(length / STANDARD_SIZE)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Setting {
    #[default]
    Appearance,
    TextSize,
    Language,
    Prefetch,
    Repository,
    Account,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AccountAction {
    LogIn,
    #[default]
    Switch,
    LogOut,
}

const SETTINGS: [Setting; 6] = [
    Setting::Appearance,
    Setting::TextSize,
    Setting::Language,
    Setting::Prefetch,
    Setting::Repository,
    Setting::Account,
];
const TEXT_SIZES: [Option<TextSize>; 3] = [Some(TextSize::Small), None, Some(TextSize::Large)];
const APPEARANCES: [Option<Appearance>; 3] =
    [None, Some(Appearance::Light), Some(Appearance::Dark)];

pub fn apply_look(preferences: &Preferences, window: Option<&mut Window>, cx: &mut App) {
    let appearance = preferences.appearance;
    // On a Mac this covers the title bar, and the pages that follow the system.
    cx.set_window_appearance(appearance.map(|appearance| match appearance {
        Appearance::Light => WindowAppearance::Light,
        Appearance::Dark => WindowAppearance::Dark,
    }));
    match appearance {
        Some(Appearance::Light) => Theme::change(ThemeMode::Light, window, cx),
        Some(Appearance::Dark) => Theme::change(ThemeMode::Dark, window, cx),
        None => Theme::sync_system_appearance(window, cx),
    }
    let scale = preferences.scale();
    Theme::update(cx, |theme| theme.font_size = px(STANDARD_SIZE * scale));
}

pub fn set_menus(cx: &mut App) {
    use gpui_kit::component::input;
    cx.set_menus([
        Menu::new("Sumi").items([
            MenuItem::action(tr!("menu.settings"), OpenSettings),
            MenuItem::action(tr!("menu.change_repo"), ChangeRepo),
            MenuItem::action(tr!("menu.check_updates"), CheckForUpdates),
            MenuItem::separator(),
            MenuItem::action(tr!("menu.quit"), Quit),
        ]),
        Menu::new(tr!("menu.edit")).items([
            // On a Mac, pages get these keys only through the menu.
            MenuItem::os_action(tr!("menu.cut"), input::Cut, OsAction::Cut),
            MenuItem::os_action(tr!("menu.copy"), input::Copy, OsAction::Copy),
            MenuItem::os_action(tr!("menu.paste"), input::Paste, OsAction::Paste),
            MenuItem::os_action(
                tr!("menu.select_all"),
                input::SelectAll,
                OsAction::SelectAll,
            ),
        ]),
    ]);
}

/// The value after or before the current one, without going around.
fn step<T: Clone + PartialEq>(values: &[T], current: &T, forward: bool) -> T {
    let index = values.iter().position(|value| value == current);
    let index = index.unwrap_or(0);
    let index = if forward {
        (index + 1).min(values.len() - 1)
    } else {
        index.saturating_sub(1)
    };
    values[index].clone()
}

fn settings() -> Vec<Setting> {
    let shown = |setting: &Setting| *setting != Setting::Prefetch || web::PREFETCHES;
    SETTINGS.into_iter().filter(shown).collect()
}

fn languages() -> Vec<Option<String>> {
    let known = language::LANGUAGES.iter();
    std::iter::once(None)
        .chain(known.map(|(code, _)| Some((*code).into())))
        .collect()
}

impl Sumi {
    pub fn open_settings(&mut self, _: &OpenSettings, window: &mut Window, cx: &mut Context<Self>) {
        // The login goes through several screens on its own.
        if self.logging_in() || self.guide == Some(Guide::Settings) {
            return;
        }
        self.commit_title(window, cx);
        self.before_settings = self.guide.replace(Guide::Settings);
        self.error = None;
        cx.notify();
    }

    /// Keeps the highlight on something that can be done.
    pub fn account_actions(&self) -> Vec<AccountAction> {
        if self.preferences.logged_out || self.blocked == Some(Guide::Start) {
            return vec![AccountAction::LogIn];
        }
        let browser = self.backend.login.available;
        match (self.backend.login.source)() {
            // The token wins over any login.
            Some(Source::Environment) => Vec::new(),
            _ if browser => vec![AccountAction::Switch, AccountAction::LogOut],
            _ => vec![AccountAction::LogOut],
        }
    }

    fn run_account_action(
        &mut self,
        action: AccountAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.account_actions().contains(&action) {
            return;
        }
        // Results that arrive later would belong to the other account.
        if self.is_sending() {
            self.error = Some(tr!("error.still_sending_account").into());
            cx.notify();
            return;
        }
        match action {
            AccountAction::LogIn => {
                self.before_settings = None;
                self.guide = Some(Guide::Start);
                self.error = None;
            }
            // The current login stays until the new one is done.
            AccountAction::Switch => {
                self.before_settings = None;
                self.switching = true;
                self.start_login(window, cx);
            }
            AccountAction::LogOut => {
                self.forget_login(cx);
                self.forget_data(cx);
                self.before_settings = None;
                self.guide = Some(Guide::Start);
                self.blocked = Some(Guide::Start);
                self.change_preferences(window, cx, |preferences| preferences.logged_out = true);
            }
        }
        cx.notify();
    }

    /// Drops what the account could see. Todos that were not sent yet stay.
    pub fn forget_data(&mut self, cx: &mut Context<Self>) {
        let page = self.pages.any();
        (self.backend.forget_data.clone())(page, cx);
        self.open_repo();
        self.repos.clear();
        self.repos_source = None;
    }

    pub fn close_settings(&mut self) {
        let before = self.before_settings.take();
        // Things may have moved on while the settings were open.
        self.guide = if self.issues.is_some() {
            None
        } else {
            self.blocked.clone().or(before)
        };
        self.error = None;
    }

    fn set_preferences(
        &mut self,
        preferences: Preferences,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.preferences == preferences {
            return;
        }
        let saved = (self.backend.save_preferences)(&preferences);
        self.error = saved.err().map(Into::into);
        self.preferences = preferences;
        apply_look(&self.preferences, Some(window), cx);
        self.pages.apply(&self.preferences);
        language::apply(self.preferences.language.as_deref());
        // These keep the text they were given.
        self.input.update(cx, |input, cx| {
            input.set_placeholder(tr!("add.placeholder"), window, cx);
        });
        self.repo_input.update(cx, |input, cx| {
            input.set_placeholder(tr!("choose.filter"), window, cx);
        });
        set_menus(cx);
        cx.notify();
    }

    pub fn change_preferences(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Preferences),
    ) {
        let mut preferences = self.preferences.clone();
        change(&mut preferences);
        self.set_preferences(preferences, window, cx);
    }

    fn set_prefetch(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.change_preferences(window, cx, |preferences| preferences.no_prefetch = !on);
        if on {
            self.pages.check = true;
        } else {
            self.pages.prefetch.stop();
        }
    }

    fn set_language(
        &mut self,
        language: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // `SUMI_LANG` wins, so there is nothing to choose.
        if language::pinned() {
            return;
        }
        self.change_preferences(window, cx, |preferences| preferences.language = language);
    }

    fn change_value(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        match self.setting {
            Setting::Appearance => {
                let next = step(&APPEARANCES, &self.preferences.appearance, forward);
                self.change_preferences(window, cx, |preferences| preferences.appearance = next);
            }
            Setting::Language => {
                let next = step(&languages(), &self.preferences.language, forward);
                self.set_language(next, window, cx);
            }
            Setting::TextSize => {
                let next = step(&TEXT_SIZES, &self.preferences.text_size, forward);
                self.change_preferences(window, cx, |preferences| preferences.text_size = next);
            }
            // The choices are on and off, in this order.
            Setting::Prefetch => self.set_prefetch(!forward, window, cx),
            Setting::Account => {
                let actions = self.account_actions();
                if !actions.is_empty() {
                    self.account_action = step(&actions, &self.account_action, forward);
                }
                cx.notify();
            }
            Setting::Repository => {}
        }
    }

    fn render_setting(
        &self,
        setting: Setting,
        label: String,
        note: Option<String>,
        control: gpui_kit::Div,
        colors: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        div()
            .id(("setting", setting as usize))
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .w_full()
            .px(dp(10.))
            .py(dp(10.))
            .rounded(px(6.))
            .when(self.setting == setting, |row| row.bg(colors.selection))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.setting = setting;
                cx.notify();
            }))
            .child(div().v_flex().child(label).children(note.map(|note| {
                div()
                    .text_size(dp(12.))
                    .line_height(dp(18.))
                    .text_color(colors.muted)
                    .child(note)
            })))
            .child(control)
    }

    pub fn render_settings(
        &self,
        colors: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let choice = |id: SharedString, label: SharedString, selected: bool| {
            div()
                .id(id)
                .role(Role::RadioButton)
                .aria_selected(selected)
                .px_3()
                .py(dp(3.))
                .rounded(px(5.))
                .text_size(dp(13.))
                .cursor_pointer()
                .text_color(if selected { colors.text } else { colors.muted })
                .when(selected, |choice| {
                    choice
                        .bg(colors.background)
                        .border_1()
                        .border_color(colors.ring)
                })
                .when(!selected, |choice| {
                    choice
                        .border_1()
                        .border_color(gpui_kit::transparent_black())
                        .hover(|choice| choice.text_color(colors.text))
                })
                .child(label)
        };
        let group = || div().flex().flex_none().gap(dp(2.));

        let appearances = group().children(APPEARANCES.map(|appearance| {
            let (id, label) = match appearance {
                None => ("system", tr!("settings.system")),
                Some(Appearance::Light) => ("light", tr!("settings.light")),
                Some(Appearance::Dark) => ("dark", tr!("settings.dark")),
            };
            choice(
                id.into(),
                label.into(),
                self.preferences.appearance == appearance,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.setting = Setting::Appearance;
                this.change_preferences(window, cx, |preferences| {
                    preferences.appearance = appearance;
                });
            }))
        }));
        let languages = group().children(languages().into_iter().map(|language| {
            let known = language::LANGUAGES.iter();
            let label = known
                .filter(|(code, _)| Some(*code) == language.as_deref())
                .map(|(_, name)| (*name).to_string())
                .next()
                .unwrap_or_else(|| tr!("settings.system"));
            let id = format!("language-{}", language.as_deref().unwrap_or("system"));
            choice(
                id.into(),
                label.into(),
                self.preferences.language == language,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.setting = Setting::Language;
                this.set_language(language.clone(), window, cx);
            }))
        }));
        let repository = choice("change-repo".into(), tr!("settings.change").into(), true)
            .role(Role::Button)
            .on_click(cx.listener(|this, _, window, cx| {
                this.setting = Setting::Repository;
                this.change_repo(&ChangeRepo, window, cx);
            }));
        let text_sizes = group().children(TEXT_SIZES.map(|size| {
            let (id, label) = match size {
                Some(TextSize::Small) => ("small", tr!("settings.small")),
                None => ("standard", tr!("settings.standard")),
                Some(TextSize::Large) => ("large", tr!("settings.large")),
            };
            choice(id.into(), label.into(), self.preferences.text_size == size).on_click(
                cx.listener(move |this, _, window, cx| {
                    this.setting = Setting::TextSize;
                    this.change_preferences(window, cx, |preferences| {
                        preferences.text_size = size;
                    });
                }),
            )
        }));
        let prefetch = web::PREFETCHES.then(|| {
            let choices = [
                (true, "prefetch-on", tr!("settings.on")),
                (false, "prefetch-off", tr!("settings.off")),
            ];
            let refresh = (!self.preferences.no_prefetch).then(|| {
                choice(
                    "refresh-cache".into(),
                    tr!("settings.refresh_cache").into(),
                    false,
                )
                .role(Role::Button)
                .ml_2()
                .on_click(cx.listener(|this, _, window, cx| {
                    this.setting = Setting::Prefetch;
                    this.refresh_cache(window, cx);
                }))
            });
            group()
                .children(choices.map(|(on, id, label)| {
                    choice(id.into(), label.into(), self.preferences.no_prefetch != on).on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.setting = Setting::Prefetch;
                            this.set_prefetch(on, window, cx);
                        }),
                    )
                }))
                .children(refresh)
        });
        let actions = self.account_actions();
        let account_note = if actions == [AccountAction::LogIn] {
            Some(tr!("settings.logged_out"))
        } else {
            (self.backend.login.source)().map(|source| match source {
                Source::Browser => tr!("settings.by_browser"),
                Source::GitHubCli => tr!("settings.by_gh"),
                Source::Environment => tr!("settings.by_token"),
            })
        };
        let on_account = self.setting == Setting::Account;
        let account = group().children(actions.into_iter().map(|action| {
            let (id, label) = match action {
                AccountAction::LogIn => ("log-in", tr!("settings.log_in")),
                AccountAction::Switch => ("switch", tr!("settings.switch")),
                AccountAction::LogOut => ("log-out", tr!("settings.log_out")),
            };
            // The frame shows what Enter would do.
            choice(
                id.into(),
                label.into(),
                on_account && self.account_action == action,
            )
            .role(Role::Button)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.setting = Setting::Account;
                this.account_action = action;
                this.run_account_action(action, window, cx);
            }))
        }));
        let repo = self.backend.repo.clone();
        let language_note = language::pinned().then(|| tr!("settings.language_pinned"));

        div()
            .v_flex()
            .w_full()
            .gap(dp(2.))
            .child(
                div()
                    .px(dp(10.))
                    .pb_3()
                    .text_size(dp(20.))
                    .line_height(dp(28.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr!("settings.title")),
            )
            .child(self.render_setting(
                Setting::Appearance,
                tr!("settings.appearance"),
                None,
                appearances,
                colors,
                cx,
            ))
            .child(self.render_setting(
                Setting::TextSize,
                tr!("settings.text_size"),
                None,
                text_sizes,
                colors,
                cx,
            ))
            .child(self.render_setting(
                Setting::Language,
                tr!("settings.language"),
                language_note,
                languages,
                colors,
                cx,
            ))
            .children(prefetch.map(|prefetch| {
                self.render_setting(
                    Setting::Prefetch,
                    tr!("settings.prefetch"),
                    Some(tr!("settings.prefetch_note")),
                    prefetch,
                    colors,
                    cx,
                )
            }))
            .child(self.render_setting(
                Setting::Repository,
                tr!("settings.repository"),
                repo,
                group().child(repository),
                colors,
                cx,
            ))
            .child(self.render_setting(
                Setting::Account,
                tr!("settings.account"),
                account_note,
                account,
                colors,
                cx,
            ))
    }

    /// Called first for `Enter`, which otherwise goes on with the guide.
    pub fn proceed_in_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.setting {
            Setting::Repository => self.change_repo(&ChangeRepo, window, cx),
            Setting::Account => self.run_account_action(self.account_action, window, cx),
            Setting::Prefetch => self.refresh_cache(window, cx),
            _ => {}
        }
    }

    pub fn next_setting(&mut self, _: &NextSetting, _: &mut Window, cx: &mut Context<Self>) {
        self.highlight_setting(step(&settings(), &self.setting, true), cx);
    }

    pub fn previous_setting(
        &mut self,
        _: &PreviousSetting,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.highlight_setting(step(&settings(), &self.setting, false), cx);
    }

    fn highlight_setting(&mut self, setting: Setting, cx: &mut Context<Self>) {
        self.setting = setting;
        if setting == Setting::Account
            && let Some(first) = self.account_actions().first()
        {
            self.account_action = *first;
        }
        cx.notify();
    }

    pub fn next_value(&mut self, _: &NextValue, window: &mut Window, cx: &mut Context<Self>) {
        self.change_value(true, window, cx);
    }

    pub fn previous_value(
        &mut self,
        _: &PreviousValue,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change_value(false, window, cx);
    }
}
