// gpui-kitのマクロは `gpui::` を参照するため、別名を用意しておく。
extern crate gpui_kit as gpui;

use gpui_kit::component::{
    ActiveTheme as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    input::{Input, InputEvent, InputState},
};
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, TaskExt as _,
    TitlebarOptions, Window, WindowBounds, WindowOptions, div, px, size,
};

/// 動作確認用の画面。追加した内容はメモリ上だけに持つ。
struct Sumi {
    input: Entity<InputState>,
    todos: Vec<SharedString>,
    _subscription: Subscription,
}

impl Sumi {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("やることを書いてEnter"));
        let subscription = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.add(window, cx);
            }
        });
        input.update(cx, |input, cx| input.focus(window, cx));

        Self {
            input,
            todos: Vec::new(),
            _subscription: subscription,
        }
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.input.read(cx).value().trim().to_string();
        if !title.is_empty() {
            self.todos.insert(0, title.into());
            self.input
                .update(cx, |input, cx| input.set_value("", window, cx));
            cx.notify();
        }
        // ボタンで追加した後も、続けて入力できるようにする。
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }
}

impl Render for Sumi {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;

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
                    .id("todos")
                    .v_flex()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(self.todos.iter().map(|todo| {
                        div()
                            .py_2()
                            .border_b_1()
                            .border_color(border)
                            .child(todo.clone())
                    })),
            )
    }
}

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);

            // Macは最後のウィンドウを閉じてもアプリが残るため、明示的に終了する。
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
            gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Sumi::new(window, cx)))
                .detach_and_log_err(cx);
            cx.activate(true);
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{TestAppContext, VisualTestContext, component::Root};

    fn open(cx: &mut TestAppContext) -> (Entity<Sumi>, &mut VisualTestContext) {
        cx.update(gpui_kit::init);
        let mut sumi = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| Sumi::new(window, cx));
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
            assert_eq!(sumi.todos, ["second", "牛乳を買う"]);
            assert_eq!(sumi.input.read(cx).value(), "");
        });
    }

    #[gpui_kit::test]
    fn blank_text_is_not_added(cx: &mut TestAppContext) {
        let (sumi, cx) = open(cx);

        cx.simulate_input("  ");
        cx.simulate_keystrokes("enter");

        sumi.read_with(cx, |sumi, _| assert!(sumi.todos.is_empty()));
    }
}
