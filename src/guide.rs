//! The screen that walks through logging in, shown instead of the list until it can be read.

use std::{sync::Arc, time::Duration};

use gpui_kit::component::{
    Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
};
use gpui_kit::{
    ClipboardItem, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};

use crate::{
    Sumi,
    auth::{self, DeviceCode, Poll, Source},
    palette::Palette,
    render_hint,
};

pub const GUIDE_CONTEXT: &str = "Guide";
const GH_LOGIN: &str = "gh auth login";
const GH_SITE: &str = "https://cli.github.com";

gpui_kit::actions!(guide, [Proceed, Back]);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Guide {
    Start,
    /// Asking GitHub for a code.
    Starting,
    /// The user is entering this code on GitHub.
    Waiting(SharedString),
    /// Logged in. Reading the list for the first time.
    Checking,
    /// Logged in, but the repository cannot be seen.
    NoAccess(Source),
}

/// The browser login. Replaced in tests.
#[derive(Clone)]
pub struct Login {
    pub available: bool,
    pub begin: Arc<dyn Fn() -> Result<DeviceCode, String> + Send + Sync>,
    pub poll: Arc<dyn Fn(&DeviceCode) -> Poll + Send + Sync>,
    pub forget: Arc<dyn Fn() + Send + Sync>,
}

impl Login {
    pub fn github() -> Self {
        Self {
            available: auth::browser_login_available(),
            begin: Arc::new(auth::begin_login),
            poll: Arc::new(auth::poll_login),
            forget: Arc::new(auth::forget_login),
        }
    }
}

impl Sumi {
    /// The list cannot be read until the user does something about it.
    pub fn block(&mut self, guide: Guide) {
        // A cached list is still useful, so do not cover it uninvited.
        let covering = self.issues.is_none() || self.guide.is_some();
        // A reload from before this login says nothing about it.
        if covering && !matches!(self.guide, Some(Guide::Starting | Guide::Waiting(_))) {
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
        if matches!(self.guide, Some(Guide::Start | Guide::NoAccess(_))) {
            self.reload(cx);
        }
    }

    pub fn guide_proceed(&mut self, _: &Proceed, _: &mut Window, cx: &mut Context<Self>) {
        match &self.guide {
            Some(Guide::Start) if self.backend.login.available => self.start_login(cx),
            Some(Guide::Waiting(_)) => cx.open_url(&auth::device_url()),
            Some(Guide::NoAccess(Source::Browser)) => cx.open_url(&auth::install_url()),
            _ => self.check_again(cx),
        }
    }

    pub fn guide_back(&mut self, _: &Back, _: &mut Window, cx: &mut Context<Self>) {
        match self.guide {
            Some(Guide::Starting | Guide::Waiting(_)) => {
                self.login_task = None;
                self.guide = Some(Guide::Start);
            }
            Some(Guide::Start | Guide::NoAccess(_)) if self.issues.is_some() => self.guide = None,
            _ => return,
        }
        cx.notify();
    }

    fn log_in_again(&mut self, cx: &mut Context<Self>) {
        let forget = self.backend.login.forget.clone();
        cx.background_executor()
            .spawn(async move { forget() })
            .detach();
        self.guide = Some(Guide::Start);
        self.error = None;
        cx.notify();
    }

    fn start_login(&mut self, cx: &mut Context<Self>) {
        self.guide = Some(Guide::Starting);
        self.error = None;
        cx.notify();

        let login = self.backend.login.clone();
        // Replacing or clearing the task stops polling.
        self.login_task = Some(cx.spawn(async move |this, cx| {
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
                        this.update(cx, |this, cx| {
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
        self.guide = Some(Guide::Start);
        self.error = Some(error.into());
        cx.notify();
    }

    pub fn render_guide(
        &self,
        guide: &Guide,
        colors: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let repo = self.backend.repo.as_deref().unwrap_or_default();
        let browser = self.backend.login.available;
        let title = |text: &'static str| {
            div()
                .text_size(px(20.))
                .line_height(px(28.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(text)
        };
        let muted = |text: String| div().text_color(colors.muted).child(text);
        let page = div().v_flex().items_start().gap_3().w_full();

        let page = match guide {
            Guide::Start => page
                .child(title("sumi へようこそ"))
                .child(muted(format!(
                    "todoは、GitHubの {repo} にissueとして保存します。はじめに、GitHubにログインしてください。"
                )))
                .when(browser, |page| {
                    page.child(
                        Button::new("browser-login")
                            .primary()
                            .large()
                            .mt_2()
                            .label("ブラウザでログイン")
                            .on_click(cx.listener(|this, _, _, cx| this.start_login(cx))),
                    )
                })
                .child(self.render_gh(browser, colors, cx)),
            Guide::Starting => page
                .child(title("ログインの準備をしています"))
                .child(muted("GitHubに接続しています…".into())),
            Guide::Waiting(code) => page
                .child(title("ブラウザでコードを入力"))
                .child(muted(
                    "開いたGitHubのページに、このコードを貼り付けて承認してください。コードはコピー済みです。"
                        .into(),
                ))
                .child(
                    div()
                        .my_2()
                        .px_5()
                        .py_3()
                        .rounded(px(8.))
                        .bg(colors.selection)
                        .font_family("Menlo")
                        .text_size(px(26.))
                        .line_height(px(34.))
                        .child(code.clone()),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            Button::new("open-github")
                                .primary()
                                .label("ページを開き直す")
                                .on_click(|_, _, cx| cx.open_url(&auth::device_url())),
                        )
                        .child({
                            let code = code.to_string();
                            Button::new("copy-code")
                                .outline()
                                .label("コードをコピー")
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(code.clone()))
                                })
                        }),
                )
                .child(muted("承認されると、自動で先へ進みます…".into())),
            Guide::Checking => page
                .child(title("ログインしました"))
                .child(muted("todoを読み込んでいます…".into())),
            Guide::NoAccess(Source::Browser) => page
                .child(title("あと少しです"))
                .child(muted(format!(
                    "ログインできました。次に、sumiが {repo} を使えるようにしてください。GitHubのページで「Only select repositories」を選び、{repo} を指定します。"
                )))
                .child(
                    Button::new("give-access")
                        .primary()
                        .large()
                        .mt_2()
                        .label("GitHubで許可する")
                        .on_click(|_, _, cx| cx.open_url(&auth::install_url())),
                )
                .child(muted(format!(
                    "許可して戻ると、自動で先へ進みます。進まないときは、GitHubに {repo} があるか確かめてください。"
                )))
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .ml(px(-8.))
                        .child(
                            Button::new("check-again")
                                .ghost()
                                .small()
                                .label("もう一度確認")
                                .loading(self.loading)
                                .on_click(cx.listener(|this, _, _, cx| this.check_again(cx))),
                        )
                        .child(
                            Button::new("log-in-again")
                                .ghost()
                                .small()
                                .label("別のアカウントでログイン")
                                .on_click(cx.listener(|this, _, _, cx| this.log_in_again(cx))),
                        ),
                ),
            Guide::NoAccess(_) => page
                .child(title("リポジトリが見つかりません"))
                .child(muted(format!(
                    "ログインはできていますが、{repo} が見つからないか、見る権限がありません。"
                )))
                .child(muted(
                    "ほかのリポジトリを使うときは、環境変数 SUMI_REPO に owner/name の形で指定して、起動し直してください。"
                        .into(),
                ))
                .child(
                    Button::new("check-again")
                        .primary()
                        .mt_2()
                        .label("もう一度確認")
                        .loading(self.loading)
                        .on_click(cx.listener(|this, _, _, cx| this.check_again(cx))),
                )
                .when(browser, |page| {
                    page.child(
                        Button::new("browser-login")
                            .ghost()
                            .small()
                            .label("ブラウザでログインし直す")
                            .on_click(cx.listener(|this, _, _, cx| this.start_login(cx))),
                    )
                }),
        };

        div()
            .key_context(GUIDE_CONTEXT)
            .track_focus(&self.guide_focus)
            .on_action(cx.listener(Self::guide_proceed))
            .on_action(cx.listener(Self::guide_back))
            .v_flex()
            .size_full()
            .bg(colors.background)
            .text_color(colors.text)
            .text_size(px(14.))
            .line_height(px(22.))
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_h_0()
                    .justify_center()
                    .px(px(40.))
                    .gap_4()
                    .child(page)
                    .children(self.error.clone().map(|error| {
                        div()
                            .text_size(px(13.))
                            .text_color(colors.vermilion)
                            .child(error)
                    })),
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
                    .line_height(px(20.))
                    .text_color(colors.muted)
                    .children(
                        self.guide_hints(guide)
                            .into_iter()
                            .map(|(keys, label)| render_hint(keys, label, colors)),
                    ),
            )
    }

    fn render_gh(
        &self,
        browser: bool,
        colors: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let lead = if browser {
            "GitHub CLIを使っているなら、ターミナルでのログインでも始められます。"
        } else {
            "ターミナルで次のコマンドを実行してください。"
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
                    .child(div().font_family("Menlo").child(GH_LOGIN))
                    .child(
                        Button::new("copy-gh")
                            .ghost()
                            .small()
                            .label("コピー")
                            .on_click(|_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(GH_LOGIN.into()))
                            }),
                    ),
            )
            .child(
                div()
                    .text_color(colors.muted)
                    .child("済んだらこの画面に戻ると、自動で先へ進みます。"),
            )
            .child(
                div()
                    .flex()
                    .gap_1()
                    // Line the labels up with the text above.
                    .ml(px(-8.))
                    .child(
                        Button::new("check-again")
                            .ghost()
                            .small()
                            .label("もう一度確認")
                            .loading(self.loading)
                            .on_click(cx.listener(|this, _, _, cx| this.check_again(cx))),
                    )
                    .child(
                        Button::new("install-gh")
                            .ghost()
                            .small()
                            .label("GitHub CLIを入れる")
                            .on_click(|_, _, cx| cx.open_url(GH_SITE)),
                    ),
            )
    }

    fn guide_hints(&self, guide: &Guide) -> Vec<(&'static str, &'static str)> {
        let enter = match guide {
            Guide::Start if self.backend.login.available => Some("ブラウザでログイン"),
            Guide::Start => Some("もう一度確認"),
            Guide::Waiting(_) => Some("ページを開き直す"),
            Guide::NoAccess(Source::Browser) => Some("GitHubで許可する"),
            Guide::NoAccess(_) => Some("もう一度確認"),
            Guide::Starting | Guide::Checking => None,
        };
        let escape = match guide {
            Guide::Starting | Guide::Waiting(_) => Some("やめる"),
            Guide::Start | Guide::NoAccess(_) if self.issues.is_some() => Some("一覧へ"),
            _ => None,
        };
        let hint = |keys, label: Option<_>| label.map(|label| (keys, label));
        hint("enter", enter)
            .into_iter()
            .chain(hint("esc", escape))
            .collect()
    }
}
