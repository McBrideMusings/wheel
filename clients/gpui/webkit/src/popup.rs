//! A browser page's `window.open` popup: a small window holding the child web view WebKit asked
//! for, so the page keeps `window.opener` and a sign-in popup (Google, Apple, Microsoft) can hand
//! its result back. The window closes when the page calls `window.close()` or the person closes it.
use crate::{
    main_thread,
    pages::{Pages, silence},
    platform,
};
use block2::DynBlock;
use objc2::{
    DefinedClass, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_app_kit::{NSBackingStoreType, NSWindow, NSWindowDelegate, NSWindowStyleMask};
use objc2_foundation::{NSArray, NSNotification, NSPoint, NSRect, NSSize, NSString, NSURL};
use objc2_web_kit::{
    WKFrameInfo, WKNavigation, WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate, WKOpenPanelParameters, WKUIDelegate, WKWebView, WKWebViewConfiguration, WKWindowFeatures,
};
use std::rc::{Rc, Weak};

/// The size a popup opens at when the page names none.
const DEFAULT_SIZE: (f64, f64) = (500., 640.);

/// A popup window and what keeps its page alive.
pub struct Popup {
    pub id: u64,
    window: Retained<NSWindow>,
    view: Retained<WKWebView>,
    delegate: Retained<PopupDelegate>,
}

impl Popup {
    /// The window, to close it without holding the list that owns the popup.
    pub fn window(&self) -> Retained<NSWindow> {
        self.window.clone()
    }

    /// The popup's page, which `window.open` returns to WebKit.
    pub fn view(&self) -> Retained<WKWebView> {
        self.view.clone()
    }

    /// Lets go of the delegates so no call reaches a popup that is gone, and silences its page.
    pub fn release(&self) {
        platform::dismiss_chooser(&self.view);
        unsafe {
            self.view.setNavigationDelegate(None);
            self.view.setUIDelegate(None);
            self.view.stopLoading();
        }
        silence(&self.view);
        self.window.setDelegate(None);
        let _ = &self.delegate;
    }
}

pub struct PopupIvars {
    id: u64,
    pages: Weak<Pages>,
}

define_class!(
    /// One popup's navigation, UI and window events.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "WheelPopupDelegate"]
    #[ivars = PopupIvars]
    pub struct PopupDelegate;

    unsafe impl NSObjectProtocol for PopupDelegate {}

    unsafe impl WKNavigationDelegate for PopupDelegate {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide_action(&self, _web: &WKWebView, action: &WKNavigationAction, handler: &DynBlock<dyn Fn(WKNavigationActionPolicy)>) {
            let scheme = unsafe { action.request() }.URL().and_then(|u| u.scheme()).map(|s| s.to_string().to_lowercase()).unwrap_or_default();
            let allow = matches!(scheme.as_str(), "http" | "https" | "about");
            handler.call((if allow { WKNavigationActionPolicy::Allow } else { WKNavigationActionPolicy::Cancel },));
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        fn did_finish(&self, web: &WKWebView, _navigation: Option<&WKNavigation>) {
            if let Some(p) = self.pages() {
                p.popup_titled(self.ivars().id, unsafe { web.title() }.map(|t| t.to_string()).unwrap_or_default());
            }
        }
    }

    unsafe impl WKUIDelegate for PopupDelegate {
        #[unsafe(method(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:))]
        fn run_open_panel(&self, web: &WKWebView, parameters: &WKOpenPanelParameters, _frame: &WKFrameInfo, handler: &DynBlock<dyn Fn(*mut NSArray<NSURL>)>) {
            platform::choose_files(web, parameters, handler, |line| {
                if let Some(p) = self.pages() {
                    p.log(format!("popup {}: {line}", self.ivars().id));
                }
            });
        }

        #[unsafe(method(webViewDidClose:))]
        fn did_close(&self, _web: &WKWebView) {
            if let Some(p) = self.pages() {
                p.close_popup(self.ivars().id);
            }
        }
    }

    unsafe impl NSWindowDelegate for PopupDelegate {
        #[unsafe(method(windowWillClose:))]
        fn will_close(&self, _notification: &NSNotification) {
            if let Some(p) = self.pages() {
                p.drop_popup(self.ivars().id);
            }
        }
    }
);

impl PopupDelegate {
    fn pages(&self) -> Option<Rc<Pages>> {
        self.ivars().pages.upgrade()
    }
}

/// The popup `id` for the page that asked for a window with `configuration` (the one WebKit
/// passed, which ties the child to its opener), sized by `features`. `show` is false in test
/// mode, where no window is ever shown.
pub fn open(id: u64, pages: Weak<Pages>, configuration: &WKWebViewConfiguration, features: &WKWindowFeatures, show: bool) -> Popup {
    let mtm = main_thread();
    let size = |n: Option<Retained<objc2_foundation::NSNumber>>, default: f64| n.map_or(default, |n| n.as_f64()).clamp(200., 1600.);
    let (width, height) = unsafe { (size(features.width(), DEFAULT_SIZE.0), size(features.height(), DEFAULT_SIZE.1)) };
    let frame = NSRect::new(NSPoint::new(0., 0.), NSSize::new(width, height));
    let delegate: Retained<PopupDelegate> = {
        let this = mtm.alloc::<PopupDelegate>().set_ivars(PopupIvars { id, pages });
        unsafe { msg_send![super(this), init] }
    };
    let view = unsafe { WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), frame, configuration) };
    unsafe {
        view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        view.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    }
    let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Resizable | NSWindowStyleMask::Miniaturizable;
    let window = unsafe { NSWindow::initWithContentRect_styleMask_backing_defer(mtm.alloc(), frame, style, NSBackingStoreType::Buffered, false) };
    unsafe { window.setReleasedWhenClosed(false) };
    window.setContentView(Some(&view));
    window.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    window.setTitle(&NSString::from_str(""));
    window.center();
    if show {
        window.makeKeyAndOrderFront(None);
    }
    Popup { id, window, view, delegate }
}

/// Puts `title` on the popup's window, for the page it finished loading.
pub fn set_title(popup: &Popup, title: &str) {
    popup.window.setTitle(&NSString::from_str(title));
}
