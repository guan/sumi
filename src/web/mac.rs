//! `WKWebView`, placed in the window by GPUI.

use std::{ptr::NonNull, rc::Rc};

use block2::RcBlock;
use gpui_kit::{
    AnyElement, App, AsyncWindowContext, FocusHandle, Focusable as _, IntoElement as _, NativeView,
};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, ProtocolObject},
};
use objc2_foundation::{
    NSDate, NSError, NSMutableURLRequest, NSNumber, NSObject, NSObjectNSKeyValueCoding as _,
    NSObjectProtocol, NSString, NSURL, NSURLRequestCachePolicy, ns_string,
};
use objc2_web_kit::{
    WKNavigation, WKNavigationAction, WKNavigationDelegate, WKScriptMessage,
    WKScriptMessageHandler, WKUIDelegate, WKUserContentController, WKUserScript,
    WKUserScriptInjectionTime, WKWebView, WKWebViewConfiguration, WKWebsiteDataStore,
    WKWindowFeatures,
};

use crate::settings::Preferences;

use super::{Event, Load, Page, Purpose, Report, SCRIPT, TRIM};

/// Codes of loads that ended because another one began, or because the page was handed over.
const NOT_FAILURES: [isize; 2] = [-999, 102];

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements, and there is no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Report]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl WKScriptMessageHandler for Delegate {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        unsafe fn message(&self, _: &WKUserContentController, message: &WKScriptMessage) {
            if let Ok(text) = unsafe { message.body() }.downcast::<NSString>() {
                self.ivars()(Event::Message(text.to_string()));
            }
        }
    }

    unsafe impl WKNavigationDelegate for Delegate {
        #[unsafe(method(webView:didStartProvisionalNavigation:))]
        unsafe fn started(&self, _: &WKWebView, _: Option<&WKNavigation>) {
            self.ivars()(Event::Started);
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        unsafe fn finished(&self, _: &WKWebView, _: Option<&WKNavigation>) {
            self.ivars()(Event::Finished);
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        unsafe fn not_started(&self, _: &WKWebView, _: Option<&WKNavigation>, error: &NSError) {
            self.failed(error);
        }

        #[unsafe(method(webView:didFailNavigation:withError:))]
        unsafe fn not_finished(&self, _: &WKWebView, _: Option<&WKNavigation>, error: &NSError) {
            self.failed(error);
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        unsafe fn crashed(&self, _: &WKWebView) {
            self.ivars()(Event::Failed);
        }
    }

    unsafe impl WKUIDelegate for Delegate {
        #[unsafe(method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        unsafe fn new_window(
            &self,
            _: &WKWebView,
            _: &WKWebViewConfiguration,
            action: &WKNavigationAction,
            _: &WKWindowFeatures,
        ) -> Option<Retained<WKWebView>> {
            let url = unsafe { action.request() }.URL();
            if let Some(url) = url.and_then(|url| url.absoluteString()) {
                self.ivars()(Event::NewWindow(url.to_string()));
            }
            None
        }
    }
);

impl Delegate {
    fn new(report: Report, main: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(main).set_ivars(report);
        unsafe { msg_send![super(this), init] }
    }

    fn failed(&self, error: &NSError) {
        if NOT_FAILURES.contains(&error.code()) {
            self.ivars()(Event::Finished);
        } else {
            self.ivars()(Event::Failed);
        }
    }
}

struct MacPage {
    view: Retained<WKWebView>,
    native: NativeView,
    /// The web view does not keep it alive.
    _delegate: Retained<Delegate>,
}

impl Drop for MacPage {
    fn drop(&mut self) {
        unsafe {
            self.view.stopLoading();
            let controller = self.view.configuration().userContentController();
            controller.removeAllScriptMessageHandlers();
        }
    }
}

pub fn open(
    report: Report,
    purpose: Purpose,
    cx: &mut AsyncWindowContext,
) -> Result<Rc<dyn Page>, String> {
    let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    let delegate = Delegate::new(report, main);
    let view = unsafe {
        let configuration = WKWebViewConfiguration::new(main);
        // `SCRIPT` still runs.
        configuration
            .defaultWebpagePreferences()
            .setAllowsContentJavaScript(purpose == Purpose::Show);
        let controller = configuration.userContentController();
        for (source, time) in [
            (TRIM, WKUserScriptInjectionTime::AtDocumentStart),
            (SCRIPT, WKUserScriptInjectionTime::AtDocumentEnd),
        ] {
            let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                WKUserScript::alloc(main),
                &NSString::from_str(source),
                time,
                true,
            );
            controller.addUserScript(&script);
        }
        controller
            .addScriptMessageHandler_name(ProtocolObject::from_ref(&*delegate), ns_string!("sumi"));
        let view = WKWebView::initWithFrame_configuration(
            WKWebView::alloc(main),
            Default::default(),
            &configuration,
        );
        view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        view.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        view.setAllowsBackForwardNavigationGestures(true);
        // Until the page paints, the window shows through instead of a white area.
        let no: &AnyObject = &NSNumber::new_bool(false);
        view.setValue_forKey(Some(no), ns_string!("drawsBackground"));
        view
    };
    let pointer = NonNull::from(&*view).cast();
    // SAFETY: this is a live `NSView` in no other view hierarchy, and only GPUI places it.
    let native = cx
        .update(|window, cx| unsafe { NativeView::new(pointer, window, cx) })
        .and_then(|native| native)
        .map_err(|error| error.to_string())?;
    Ok(Rc::new(MacPage {
        view,
        native,
        _delegate: delegate,
    }))
}

impl Page for MacPage {
    fn load(&self, url: &str, how: Load) {
        let Some(url) = NSURL::URLWithString(&NSString::from_str(url)) else {
            return;
        };
        let request = NSMutableURLRequest::requestWithURL(&url);
        request.setCachePolicy(match how {
            Load::Saved => NSURLRequestCachePolicy::ReturnCacheDataElseLoad,
            Load::Fresh => NSURLRequestCachePolicy::UseProtocolCachePolicy,
        });
        unsafe { self.view.loadRequest(&request) };
    }

    fn url(&self) -> Option<String> {
        Some(unsafe { self.view.URL() }?.absoluteString()?.to_string())
    }

    /// The colors follow the app on their own.
    fn apply(&self, preferences: &Preferences) {
        unsafe { self.view.setPageZoom(preferences.scale().into()) };
    }

    fn element(&self) -> AnyElement {
        self.native.clone().into_any_element()
    }

    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.native.focus_handle(cx)
    }
}

/// Removes the login of the web views and everything they kept.
pub fn forget(_: Option<Rc<dyn Page>>, _: &mut App) {
    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    unsafe {
        WKWebsiteDataStore::defaultDataStore(main)
            .removeDataOfTypes_modifiedSince_completionHandler(
                &WKWebsiteDataStore::allWebsiteDataTypes(main),
                &NSDate::distantPast(),
                &RcBlock::new(|| {}),
            );
    }
}
