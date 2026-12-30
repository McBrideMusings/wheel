//! The UIKit half of the web host. A page's synthetic input, the GPU watchdog and the private
//! WebKit selectors are Mac-only; the phone answers or skips them.
use crate::main_thread;
use crate::pages::Pages;
use block2::RcBlock;
use objc2::{
    AnyThread as _, MainThreadOnly, Message as _, extern_class, extern_methods, msg_send,
    rc::{Allocated, Retained},
    runtime::{AnyObject, NSObject, ProtocolObject},
};
use objc2_foundation::{NSDictionary, NSError, NSRect, NSString, NSURL, NSURLRequest};
use objc2_ui_kit::{UIApplication, UIColor, UIGraphicsImageRenderer, UIGraphicsImageRendererContext, UIImage, UIResponder, UIScrollView, UIView};
use objc2_web_kit::{
    WKContentWorld, WKFrameInfo, WKNavigation, WKNavigationAction, WKNavigationDelegate, WKScriptMessage, WKSnapshotConfiguration,
    WKBackForwardList, WKBackForwardListItem, WKUIDelegate, WKWebViewConfiguration,
};
use serde_json::Value;
use std::{ptr::NonNull, rc::Weak};
use wheel_gpui_core::chat_links::Held;

extern_class!(
    /// objc2-web-kit declares `WKWebView` for macOS only, so this is the iOS class, with the
    /// methods the host calls, as `WKWebView.h` names them.
    #[unsafe(super(UIView, UIResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[derive(Debug, PartialEq, Eq, Hash)]
    pub struct WKWebView;
);

#[allow(non_snake_case)]
impl WKWebView {
    extern_methods!(
        #[unsafe(method(initWithFrame:configuration:))]
        #[unsafe(method_family = init)]
        pub unsafe fn initWithFrame_configuration(this: Allocated<Self>, frame: NSRect, configuration: &WKWebViewConfiguration) -> Retained<Self>;

        #[unsafe(method(configuration))]
        #[unsafe(method_family = none)]
        pub unsafe fn configuration(&self) -> Retained<WKWebViewConfiguration>;

        #[unsafe(method(setNavigationDelegate:))]
        #[unsafe(method_family = none)]
        pub unsafe fn setNavigationDelegate(&self, navigation_delegate: Option<&ProtocolObject<dyn WKNavigationDelegate>>);

        #[unsafe(method(setUIDelegate:))]
        #[unsafe(method_family = none)]
        pub unsafe fn setUIDelegate(&self, ui_delegate: Option<&ProtocolObject<dyn WKUIDelegate>>);

        #[unsafe(method(scrollView))]
        #[unsafe(method_family = none)]
        pub unsafe fn scrollView(&self) -> Retained<UIScrollView>;

        #[unsafe(method(loadRequest:))]
        #[unsafe(method_family = none)]
        pub unsafe fn loadRequest(&self, request: &NSURLRequest) -> Option<Retained<WKNavigation>>;

        #[unsafe(method(loadHTMLString:baseURL:))]
        #[unsafe(method_family = none)]
        pub unsafe fn loadHTMLString_baseURL(&self, string: &NSString, base_url: Option<&NSURL>) -> Option<Retained<WKNavigation>>;

        #[unsafe(method(loadFileURL:allowingReadAccessToURL:))]
        #[unsafe(method_family = none)]
        pub unsafe fn loadFileURL_allowingReadAccessToURL(&self, url: &NSURL, read_access_url: &NSURL) -> Option<Retained<WKNavigation>>;

        #[unsafe(method(title))]
        #[unsafe(method_family = none)]
        pub unsafe fn title(&self) -> Option<Retained<NSString>>;

        #[unsafe(method(URL))]
        #[unsafe(method_family = none)]
        pub unsafe fn URL(&self) -> Option<Retained<NSURL>>;

        #[unsafe(method(backForwardList))]
        #[unsafe(method_family = none)]
        pub unsafe fn backForwardList(&self) -> Retained<WKBackForwardList>;

        #[unsafe(method(goToBackForwardListItem:))]
        #[unsafe(method_family = none)]
        pub unsafe fn goToBackForwardListItem(&self, item: &WKBackForwardListItem) -> Option<Retained<WKNavigation>>;

        #[unsafe(method(isLoading))]
        #[unsafe(method_family = none)]
        pub unsafe fn isLoading(&self) -> bool;

        #[unsafe(method(estimatedProgress))]
        #[unsafe(method_family = none)]
        pub unsafe fn estimatedProgress(&self) -> std::ffi::c_double;

        #[unsafe(method(canGoBack))]
        #[unsafe(method_family = none)]
        pub unsafe fn canGoBack(&self) -> bool;

        #[unsafe(method(canGoForward))]
        #[unsafe(method_family = none)]
        pub unsafe fn canGoForward(&self) -> bool;

        #[unsafe(method(goBack))]
        #[unsafe(method_family = none)]
        pub unsafe fn goBack(&self) -> Option<Retained<WKNavigation>>;

        #[unsafe(method(goForward))]
        #[unsafe(method_family = none)]
        pub unsafe fn goForward(&self) -> Option<Retained<WKNavigation>>;

        #[unsafe(method(reload))]
        #[unsafe(method_family = none)]
        pub unsafe fn reload(&self) -> Option<Retained<WKNavigation>>;

        #[unsafe(method(stopLoading))]
        #[unsafe(method_family = none)]
        pub unsafe fn stopLoading(&self);

        #[unsafe(method(setAllMediaPlaybackSuspended:completionHandler:))]
        #[unsafe(method_family = none)]
        pub unsafe fn setAllMediaPlaybackSuspended_completionHandler(&self, suspended: bool, completion_handler: Option<&block2::DynBlock<dyn Fn()>>);

        #[unsafe(method(setAllowsBackForwardNavigationGestures:))]
        #[unsafe(method_family = none)]
        pub unsafe fn setAllowsBackForwardNavigationGestures(&self, allows_back_forward_navigation_gestures: bool);

        #[unsafe(method(setUnderPageBackgroundColor:))]
        #[unsafe(method_family = none)]
        pub unsafe fn setUnderPageBackgroundColor(&self, under_page_background_color: Option<&UIColor>);

        #[unsafe(method(setInspectable:))]
        #[unsafe(method_family = none)]
        pub unsafe fn setInspectable(&self, inspectable: bool);

        #[unsafe(method(evaluateJavaScript:completionHandler:))]
        #[unsafe(method_family = none)]
        pub unsafe fn evaluateJavaScript_completionHandler(&self, java_script_string: &NSString, completion_handler: Option<&block2::DynBlock<dyn Fn(*mut AnyObject, *mut NSError)>>);

        #[unsafe(method(evaluateJavaScript:inFrame:inContentWorld:completionHandler:))]
        #[unsafe(method_family = none)]
        pub unsafe fn evaluateJavaScript_inFrame_inContentWorld_completionHandler(
            &self,
            java_script_string: &NSString,
            frame: Option<&WKFrameInfo>,
            content_world: &WKContentWorld,
            completion_handler: Option<&block2::DynBlock<dyn Fn(*mut AnyObject, *mut NSError)>>,
        );

        #[unsafe(method(callAsyncJavaScript:arguments:inFrame:inContentWorld:completionHandler:))]
        #[unsafe(method_family = none)]
        pub unsafe fn callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(
            &self,
            function_body: &NSString,
            arguments: Option<&NSDictionary<NSString, AnyObject>>,
            frame: Option<&WKFrameInfo>,
            content_world: &WKContentWorld,
            completion_handler: Option<&block2::DynBlock<dyn Fn(*mut AnyObject, *mut NSError)>>,
        );

        #[unsafe(method(takeSnapshotWithConfiguration:completionHandler:))]
        #[unsafe(method_family = none)]
        pub unsafe fn takeSnapshotWithConfiguration_completionHandler(&self, snapshot_configuration: Option<&WKSnapshotConfiguration>, completion_handler: &block2::DynBlock<dyn Fn(*mut UIImage, *mut NSError)>);
    );
}

/// `WKScriptMessage.webView`, which objc2-web-kit declares for macOS only.
#[allow(non_snake_case)]
pub trait MessageView {
    unsafe fn webView(&self) -> Option<Retained<WKWebView>>;
}

impl MessageView for WKScriptMessage {
    unsafe fn webView(&self) -> Option<Retained<WKWebView>> {
        unsafe { msg_send![self, webView] }
    }
}

pub type Slot = UIView;
pub type Image = UIImage;

/// Neither WebKit process id is read on the phone.
pub fn process_id(_view: &WKWebView, _gpu: bool) -> i32 {
    0
}

pub fn pane_view(configuration: &WKWebViewConfiguration) -> Retained<WKWebView> {
    unsafe { WKWebView::initWithFrame_configuration(WKWebView::alloc(main_thread()), NSRect::ZERO, configuration) }
}

/// The phone has no GPU process to watch.
#[derive(Default)]
pub struct GpuWatch;

impl GpuWatch {
    pub fn start(&self, _pages: Weak<Pages>) {}
}

/// Whether `view` or a view under it is the first responder.
pub fn focused(first_responder: Option<&Slot>, view: &WKWebView) -> bool {
    let view: &Slot = view;
    first_responder.is_some_and(|r| std::ptr::eq(r, view) || r.isDescendantOfView(view))
}

/// Hand a link nobody's page handles to whatever on the phone opens it.
pub fn open_url(target: &objc2_foundation::NSURL) {
    // SAFETY: no completion handler, and the options dictionary is empty.
    unsafe { UIApplication::sharedApplication(main_thread()).openURL_options_completionHandler(target, &NSDictionary::new(), None) };
}

/// See-through, so a page whose CSS sets no background shows what the plugin page draws under it.
pub fn make_transparent(view: &WKWebView) {
    let clear = UIColor::clearColor();
    view.setOpaque(false);
    view.setBackgroundColor(Some(&clear));
    unsafe {
        view.scrollView().setBackgroundColor(Some(&clear));
        view.setUnderPageBackgroundColor(Some(&clear));
    }
}

/// `image` as a PNG, keeping its pixels.
pub fn image_png(image: &Image) -> Option<Vec<u8>> {
    image.png_representation().map(|d| d.to_vec())
}

/// `view` drawn by UIKit, as a PNG: a view showing no page, which WebKit may never snapshot.
pub fn cached_png(view: &Slot) -> Option<Vec<u8>> {
    let renderer = UIGraphicsImageRenderer::initWithBounds(UIGraphicsImageRenderer::alloc(), view.bounds());
    let view = view.retain();
    let draw = RcBlock::new(move |_: NonNull<UIGraphicsImageRendererContext>| {
        view.drawViewHierarchyInRect_afterScreenUpdates(view.bounds(), true);
    });
    // SAFETY: the block lives through the call, which runs it synchronously.
    Some(unsafe { renderer.PNGDataWithActions(RcBlock::as_ptr(&draw)) }.to_vec())
}

/// The phone has no modifier keys on a tap.
pub fn held_of(_action: &WKNavigationAction) -> Held {
    Held::default()
}

pub fn act(action: &str, _request: Value, _view: Retained<WKWebView>, done: Box<dyn FnOnce(Result<String, String>)>) {
    done(Err(format!("{action} is not on the phone yet")))
}
