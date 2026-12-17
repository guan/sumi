//! WebView2, as a child window over the area that GPUI leaves for it.

use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    time::Duration,
};

use gpui_kit::{
    AnyElement, App, AsyncWindowContext, Bounds, FocusHandle, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Pixels, Styled as _, canvas, div,
};
use wry::{
    NewWindowResponse, PageLoadEvent, Rect, Theme, WebContext, WebView, WebViewBuilder,
    WebViewExtWindows as _,
    dpi::{LogicalPosition, LogicalSize},
    raw_window_handle::{HandleError, HasWindowHandle, RawWindowHandle, WindowHandle},
};

use crate::settings::{Appearance, Preferences};

use super::{Event, Load, Page, Purpose, Report, SCRIPT, TRIM};

/// How long WebView2 gets to remove what it kept.
const CLEAR_TIME: Duration = Duration::from_secs(5);

struct WindowsPage {
    view: Rc<WebView>,
    focus: FocusHandle,
    placed: Rc<RefCell<Option<Bounds<Pixels>>>>,
    shown: Cell<bool>,
    focused: Cell<bool>,
    _context: WebContext,
}

struct Parent(RawWindowHandle);

impl HasWindowHandle for Parent {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        // SAFETY: the window outlives this value, which is only used while creating the web view.
        Ok(unsafe { WindowHandle::borrow_raw(self.0) })
    }
}

/// The default is next to the program, which may not be writable.
fn directory() -> Option<PathBuf> {
    Some(dirs::data_local_dir()?.join("sumi").join("web"))
}

pub fn open(
    report: Report,
    _: Purpose,
    cx: &mut AsyncWindowContext,
) -> Result<Rc<dyn Page>, String> {
    let (parent, focus) = cx
        .update(|window, cx| {
            let handle = HasWindowHandle::window_handle(window).map(|handle| handle.as_raw());
            (handle, cx.focus_handle())
        })
        .map_err(|error| error.to_string())?;
    let parent = Parent(parent.map_err(|error| error.to_string())?);
    let mut context = WebContext::new(directory());
    let (message, window, load) = (report.clone(), report.clone(), report);
    let view = WebViewBuilder::new_with_web_context(&mut context)
        .with_visible(false)
        .with_focused(false)
        .with_initialization_script_for_main_only(TRIM, true)
        .with_initialization_script_for_main_only(SCRIPT, true)
        .with_ipc_handler(move |request| message(Event::Message(request.into_body())))
        .with_new_window_req_handler(move |url, _| {
            window(Event::NewWindow(url));
            NewWindowResponse::Deny
        })
        .with_on_page_load_handler(move |event, _| {
            load(match event {
                PageLoadEvent::Started => Event::Started,
                PageLoadEvent::Finished => Event::Finished,
            });
        })
        .build_as_child(&parent)
        .map_err(|error| error.to_string())?;
    Ok(Rc::new(WindowsPage {
        view: Rc::new(view),
        focus,
        placed: Rc::default(),
        shown: Cell::new(false),
        focused: Cell::new(false),
        _context: context,
    }))
}

impl Page for WindowsPage {
    /// WebView2 cannot be told to prefer its copy, so GitHub is always asked whether it is current.
    fn load(&self, url: &str, _: Load) {
        self.view.load_url(url).ok();
    }

    fn url(&self) -> Option<String> {
        self.view.url().ok()
    }

    fn element(&self) -> AnyElement {
        let (view, placed) = (self.view.clone(), self.placed.clone());
        div()
            .track_focus(&self.focus)
            .size_full()
            .child(
                canvas(
                    move |bounds, _, _| {
                        if placed.replace(Some(bounds)) != Some(bounds) {
                            view.set_bounds(to_rect(bounds)).ok();
                        }
                    },
                    |_, _, _, _| {},
                )
                .size_full(),
            )
            .into_any_element()
    }

    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }

    fn apply(&self, preferences: &Preferences) {
        let theme = match preferences.appearance {
            None => Theme::Auto,
            Some(Appearance::Light) => Theme::Light,
            Some(Appearance::Dark) => Theme::Dark,
        };
        self.view.set_theme(theme).ok();
        self.view.zoom(preferences.scale().into()).ok();
    }

    fn clear(&self) {
        self.view.clear_all_browsing_data().ok();
    }

    fn sync(&self, shown: bool, focused: bool) {
        if self.shown.replace(shown) != shown {
            self.view.set_visible(shown).ok();
        }
        if self.focused.replace(focused) != focused {
            if focused {
                self.view.focus().ok();
            } else {
                self.view.focus_parent().ok();
            }
        }
    }
}

fn to_rect(bounds: Bounds<Pixels>) -> Rect {
    let logical = |value: Pixels| f64::from(f32::from(value));
    Rect {
        position: LogicalPosition::new(logical(bounds.origin.x), logical(bounds.origin.y)).into(),
        size: LogicalSize::new(logical(bounds.size.width), logical(bounds.size.height)).into(),
    }
}

/// Removes the login of the web views and everything they kept.
pub fn forget(page: Option<Rc<dyn Page>>, cx: &mut App) {
    let Some(page) = page else {
        // Nothing is open, so the files can go. WebView2 may still hold them right after closing.
        if let Some(directory) = directory() {
            std::fs::remove_dir_all(directory).ok();
        }
        return;
    };
    page.sync(false, false);
    page.clear();
    // Closing the web view would stop it from clearing.
    cx.spawn(async move |cx| {
        cx.background_executor().timer(CLEAR_TIME).await;
        drop(page);
    })
    .detach();
}
