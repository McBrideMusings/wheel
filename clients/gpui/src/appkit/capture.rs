//! Picturing a web page no window shows (`wheel pane shot|record`, ADR-0077): the hold that makes
//! WebKit count the page visible, at its screen's pixel density, for as long as a picture is
//! taken, and the compositor's picture of the page (`--composite`): the web view's layers as they
//! are on screen now, drawn offscreen by Core Animation's own renderer into a Metal texture, so a
//! layer the compositor scales shows as blurred as it looks. Neither asks for Screen Recording:
//! the window server's capture of a window (`_windowSnapshotInRect:withOptions:`,
//! `CGWindowListCreateImage`, ScreenCaptureKit) does, and without it draws a clear picture.
use super::main_thread;
use block2::RcBlock;
use objc2::{MainThreadOnly as _, Message as _, msg_send, rc::Retained, runtime::{AnyObject, ProtocolObject, Sel}, sel};
use objc2_app_kit::{NSBackingStoreType, NSScreen, NSView, NSWindow, NSWindowCollectionBehavior, NSWindowOrderingMode, NSWindowStyleMask};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSString};
use objc2_metal::{
    MTLBlitCommandEncoder, MTLCommandBuffer, MTLCommandEncoder, MTLCommandQueue, MTLCreateSystemDefaultDevice, MTLDevice, MTLOrigin, MTLPixelFormat,
    MTLRegion, MTLSize, MTLStorageMode, MTLTexture, MTLTextureDescriptor, MTLTextureUsage,
};
use objc2_quartz_core::{CACurrentMediaTime, CALayer, CARenderer, CATransaction, CATransform3D, kCARendererMetalCommandQueue};
use std::{cell::RefCell, collections::HashMap};
use wheel_webkit::{Capture, Hold, WKWebView};

/// What `Pages` calls on the Mac to picture a page.
pub const CAPTURE: Capture = Capture {
    record: |view, seconds, composite, done| super::film::record(view, seconds, composite, done),
    composite: |view| composite_png(view),
    hold,
};

/// A held web view, with what its first hold changed, put back when its last ends.
struct Before {
    view: Retained<WKWebView>,
    holds: u32,
    scale: f64,
    lent: Option<Lent>,
}

/// Where a web view lent to a holding window came from.
struct Lent {
    home: Retained<NSView>,
    /// The sibling the view sat under, so it goes back at the same depth.
    under: Option<Retained<NSView>>,
    frame: NSRect,
    /// Whether the view filled its home, as a pane slot's view does: it goes back filling it at the size it has now.
    filled: bool,
    window: Retained<NSWindow>,
}

thread_local! {
    /// The views held now, by address.
    static HELD: RefCell<HashMap<usize, Before>> = RefCell::default();
}

/// One hold on a view's page; dropping it ends the hold.
struct Held {
    key: usize,
}

impl Drop for Held {
    fn drop(&mut self) {
        let last = HELD.with_borrow_mut(|held| {
            let before = held.get_mut(&self.key)?;
            before.holds -= 1;
            if before.holds > 0 {
                return None;
            }
            held.remove(&self.key)
        });
        let Some(before) = last else { return };
        if let Some(lent) = before.lent {
            give_back(&before.view, lent);
        }
        set_scale(&before.view, before.scale);
        log(&before.view, "released");
    }
}

/// Hold `view`'s page visible until the `Hold` given to `ready` drops. WebKit ignores a pane's
/// window's occlusion already (`wheel_webkit::pane_view`); a view no window puts on screen (its
/// window never ordered in, minimised or hidden, or its pane's slot hidden behind another space) is
/// lent to a holding window nobody sees, and a window on no screen draws at the densest screen's
/// scale. `ready` runs once WebKit has told the page.
pub fn hold(view: &WKWebView, ready: Box<dyn FnOnce(Hold)>) {
    let key = view as *const WKWebView as usize;
    let first = HELD.with_borrow_mut(|held| {
        let before = held.entry(key).or_insert_with(|| Before { view: view.retain(), holds: 0, scale: scale_override(view), lent: None });
        before.holds += 1;
        before.holds == 1
    });
    if first {
        let lent = (!on_screen(view)).then(|| lend(view)).flatten();
        let lent_now = lent.is_some();
        HELD.with_borrow_mut(|held| {
            if let Some(before) = held.get_mut(&key) {
                before.lent = lent;
            }
        });
        if view.window().is_some_and(|w| w.screen().is_none()) {
            set_scale(view, densest_screen());
        }
        log(view, if lent_now { "held in a holding window" } else { "held" });
    }
    let held: Hold = Box::new(Held { key });
    let ready = RefCell::new(Some((ready, held)));
    let block = RcBlock::new(move || {
        if let Some((ready, held)) = ready.borrow_mut().take() {
            ready(held);
        }
    });
    if responds(view, sel!(_doAfterActivityStateUpdate:)) {
        // SAFETY: WebKit's private `-[WKWebView _doAfterActivityStateUpdate:]` takes a void block, called on the main thread.
        let _: () = unsafe { msg_send![view, _doAfterActivityStateUpdate: &*block] };
    } else {
        block.call(());
    }
}

/// Move a long-held view as what is on screen changes: a hold lends a view only when it begins,
/// so a feed calls this as its pane is shown or hidden. Lent while nothing shows it, given back
/// once its slot is shown again.
pub fn settle(view: &WKWebView) {
    let key = view as *const WKWebView as usize;
    let Some((lent, scale)) = HELD.with_borrow_mut(|held| {
        let before = held.get_mut(&key)?;
        let shown_again = before.lent.as_ref().is_some_and(|l| l.home.window().is_some_and(|w| w.isVisible()) && !l.home.isHiddenOrHasHiddenAncestor());
        Some((shown_again.then(|| before.lent.take()).flatten(), before.scale))
    }) else {
        return;
    };
    if let Some(lent) = lent {
        give_back(view, lent);
        set_scale(view, scale);
        log(view, "given back to its pane");
        return;
    }
    let lent_already = HELD.with_borrow(|held| held.get(&key).is_some_and(|b| b.lent.is_some()));
    if lent_already || on_screen(view) {
        return;
    }
    let Some(lent) = lend(view) else { return };
    HELD.with_borrow_mut(|held| {
        if let Some(before) = held.get_mut(&key) {
            before.lent = Some(lent);
        }
    });
    if view.window().is_some_and(|w| w.screen().is_none()) {
        set_scale(view, densest_screen());
    }
    log(view, "moved to a holding window");
}

/// The web view a picture lent away from `home` (a pane slot) while it is held.
pub fn lent_from(home: &NSView) -> Option<Retained<WKWebView>> {
    HELD.with_borrow(|held| held.values().find(|b| b.lent.as_ref().is_some_and(|l| std::ptr::eq(&*l.home, home))).map(|b| b.view.clone()))
}

/// Whether WebKit can count the view shown: its window is ordered in and nothing above it is hidden.
fn on_screen(view: &WKWebView) -> bool {
    view.window().is_some_and(|w| w.isVisible()) && !view.isHiddenOrHasHiddenAncestor()
}

/// Move `view` into a window of its own size that nobody sees or reaches: clear, past every
/// screen's edge, behind every window, never key (as `window::run_unseen` places a pane drawn
/// alone). None when the view has no home to go back to.
fn lend(view: &WKWebView) -> Option<Lent> {
    let home = unsafe { view.superview() }?;
    let frame = view.frame();
    let siblings = home.subviews();
    let index = siblings.iter().position(|v| std::ptr::eq(&*v, view as &NSView))?;
    let under = siblings.iter().nth(index + 1);
    let filled = frame == home.bounds();
    let mtm = main_thread();
    let rect = NSRect::new(NSPoint::ZERO, frame.size);
    // SAFETY: NSWindow's designated initializer; the window is kept until the view goes back.
    let window = unsafe { NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(mtm), rect, NSWindowStyleMask::Borderless, NSBackingStoreType::Buffered, false) };
    unsafe { window.setReleasedWhenClosed(false) };
    window.setAlphaValue(0.);
    window.setIgnoresMouseEvents(true);
    window.setHasShadow(false);
    window.setExcludedFromWindowsMenu(true);
    window.setCollectionBehavior(NSWindowCollectionBehavior::Transient | NSWindowCollectionBehavior::IgnoresCycle);
    let right = NSScreen::screens(mtm).iter().map(|s| s.frame().origin.x + s.frame().size.width).fold(0., f64::max);
    let far = NSPoint::new(right + 10_000., 0.);
    window.setFrameOrigin(far);
    window.orderBack(None);
    window.setFrameOrigin(far);
    view.removeFromSuperview();
    window.contentView()?.addSubview(view);
    view.setFrame(rect);
    Some(Lent { home, under, frame, filled, window })
}

/// Put a lent view back where it was and close its holding window.
fn give_back(view: &WKWebView, lent: Lent) {
    view.removeFromSuperview();
    let under = lent.under.filter(|u| unsafe { u.superview() }.is_some_and(|s| std::ptr::eq(&*s, &*lent.home)));
    match under {
        Some(under) => lent.home.addSubview_positioned_relativeTo(view, NSWindowOrderingMode::Below, Some(&under)),
        None => lent.home.addSubview(view),
    }
    view.setFrame(if lent.filled { lent.home.bounds() } else { lent.frame });
    lent.window.orderOut(None);
    lent.window.close();
}

/// One line in the app's log per hold and release, with the values WebKit reads.
fn log(view: &WKWebView, what: &str) {
    let screen = view.window().and_then(|w| w.screen()).map_or(0., |s| s.backingScaleFactor());
    let line = format!("capture: page {view:p} {what}, scale override {}, screen scale {screen}", scale_override(view));
    wheel_gpui_core::applog::info(wheel_gpui_core::applog::area::UI, &line);
}

fn responds(view: &WKWebView, selector: Sel) -> bool {
    // SAFETY: NSObject's respondsToSelector:.
    unsafe { msg_send![view, respondsToSelector: selector] }
}

/// The page's pixel density in place of its window's, 0 for none (WebKit's private `_overrideDeviceScaleFactor`).
fn scale_override(view: &WKWebView) -> f64 {
    // SAFETY: a CGFloat property of WKWebView (WKWebViewPrivate.h, macOS).
    if responds(view, sel!(_overrideDeviceScaleFactor)) { unsafe { msg_send![view, _overrideDeviceScaleFactor] } } else { 0. }
}

fn set_scale(view: &WKWebView, scale: f64) {
    if responds(view, sel!(_setOverrideDeviceScaleFactor:)) {
        // SAFETY: the CGFloat property's setter.
        let _: () = unsafe { msg_send![view, _setOverrideDeviceScaleFactor: scale] };
    }
}

/// The largest backing scale of the screens attached, 1 with none.
fn densest_screen() -> f64 {
    NSScreen::screens(main_thread()).iter().map(|s| s.backingScaleFactor()).fold(1., f64::max)
}

/// The pixel density `view`'s page draws at now.
fn page_scale(view: &WKWebView) -> f64 {
    let held = scale_override(view);
    if held > 0. {
        return held;
    }
    view.window().map_or_else(densest_screen, |w| w.backingScaleFactor())
}

/// The layer properties a copy keeps: geometry, contents and how they are drawn and clipped.
const KEYS: &[&str] = &[
    "bounds", "position", "anchorPoint", "anchorPointZ", "transform", "sublayerTransform", "zPosition", "contents", "contentsRect", "contentsCenter",
    "contentsScale", "contentsGravity", "contentsFormat", "opacity", "hidden", "masksToBounds", "cornerRadius", "cornerCurve", "maskedCorners",
    "backgroundColor", "borderWidth", "borderColor", "filters", "backgroundFilters", "compositingFilter", "minificationFilter", "magnificationFilter",
    "doubleSided", "geometryFlipped",
];

/// A copy of `live` as it is on screen this moment (its presentation layer: an animation's
/// current value), sharing its contents: WebKit's surfaces are drawn as they are, at their own scale.
fn copy_layer(live: &CALayer) -> Retained<CALayer> {
    // SAFETY: CALayer's presentationLayer, nil before the layer was committed.
    let shown = unsafe { live.presentationLayer() }.unwrap_or_else(|| live.retain());
    let copy = CALayer::new();
    for key in KEYS {
        let key = NSString::from_str(key);
        // SAFETY: KVC on CALayer's own properties; a nil value is skipped, so no scalar is set to nil.
        let value: Option<Retained<AnyObject>> = unsafe { msg_send![&*shown, valueForKey: &*key] };
        if let Some(value) = value {
            let _: () = unsafe { msg_send![&*copy, setValue: &*value, forKey: &*key] };
        }
    }
    if let Some(mask) = shown.mask() {
        // SAFETY: a fresh layer no other layer holds.
        unsafe { copy.setMask(Some(&copy_layer(&mask))) };
    }
    // The model layer's sublayers: a presentation layer's are presentation layers already copied from.
    if let Some(sublayers) = unsafe { live.sublayers() } {
        for sublayer in sublayers.iter() {
            copy.addSublayer(&copy_layer(&sublayer));
        }
    }
    copy
}

/// Core Animation's offscreen renderer drawing into a texture `width` x `height` pixels.
pub struct Compositor {
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    texture: Retained<ProtocolObject<dyn MTLTexture>>,
    renderer: Retained<CARenderer>,
    width: usize,
    height: usize,
}

impl Compositor {
    pub fn new(width: usize, height: usize) -> Result<Self, String> {
        if width == 0 || height == 0 {
            return Err("the page has no size".into());
        }
        let device = MTLCreateSystemDefaultDevice().ok_or("no Metal device")?;
        let queue = device.newCommandQueue().ok_or("no Metal command queue")?;
        // SAFETY: a plain 2D BGRA texture the renderer draws into and the CPU reads back.
        let texture = unsafe {
            let descriptor = MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(MTLPixelFormat::BGRA8Unorm, width, height, false);
            descriptor.setUsage(MTLTextureUsage::RenderTarget | MTLTextureUsage::ShaderRead);
            descriptor.setStorageMode(MTLStorageMode::Managed);
            device.newTextureWithDescriptor(&descriptor)
        }
        .ok_or("no texture to draw into")?;
        let queue_key: &NSString = unsafe { kCARendererMetalCommandQueue };
        let queue_value: &AnyObject = queue.as_ref();
        let options = NSDictionary::from_slices(&[queue_key], &[queue_value]);
        // SAFETY: the options name the queue the renderer encodes its work on; NSDictionary's generics are erased at run time.
        let options: &NSDictionary = unsafe { &*Retained::as_ptr(&options).cast() };
        let renderer = unsafe { CARenderer::rendererWithMTLTexture_options(&texture, Some(options)) };
        Ok(Self { queue, texture, renderer, width, height })
    }

    /// `view`'s layers as the compositor draws them this moment, as rows of BGRA pixels, top row first.
    pub fn draw(&self, view: &WKWebView) -> Result<Vec<u8>, String> {
        let layer = view.layer().ok_or("the web view has no layer")?;
        let scale = self.width as f64 / view.bounds().size.width.max(1.);
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        let root = CALayer::new();
        root.setBounds(CGRect::new(CGPoint::ZERO, CGSize::new(self.width as f64, self.height as f64)));
        root.setAnchorPoint(CGPoint::ZERO);
        root.setPosition(CGPoint::ZERO);
        let tree = copy_layer(&layer);
        tree.setAnchorPoint(CGPoint::ZERO);
        tree.setPosition(CGPoint::ZERO);
        tree.setTransform(CATransform3D::new_scale(scale, scale, 1.));
        root.addSublayer(&tree);
        self.renderer.setLayer(Some(&root));
        self.renderer.setBounds(root.bounds());
        CATransaction::commit();
        CATransaction::flush();
        // SAFETY: a null time stamp lets the renderer take the media time alone.
        unsafe { self.renderer.beginFrameAtTime_timeStamp(CACurrentMediaTime(), std::ptr::null_mut()) };
        self.renderer.addUpdateRect(root.bounds());
        self.renderer.render();
        self.renderer.endFrame();
        self.renderer.setLayer(None);
        // The renderer encoded its work on `queue`: a blit after it brings the texture back to the CPU once that work is done.
        let buffer = self.queue.commandBuffer().ok_or("no Metal command buffer")?;
        let blit = buffer.blitCommandEncoder().ok_or("no Metal blit encoder")?;
        let resource: &ProtocolObject<dyn objc2_metal::MTLResource> = ProtocolObject::from_ref(&*self.texture);
        blit.synchronizeResource(resource);
        blit.endEncoding();
        buffer.commit();
        buffer.waitUntilCompleted();
        let row = self.width * 4;
        let mut pixels = vec![0u8; row * self.height];
        let region = MTLRegion { origin: MTLOrigin { x: 0, y: 0, z: 0 }, size: MTLSize { width: self.width, height: self.height, depth: 1 } };
        // SAFETY: `pixels` holds `height` rows of `row` bytes.
        unsafe { self.texture.getBytes_bytesPerRow_fromRegion_mipmapLevel(std::ptr::NonNull::new(pixels.as_mut_ptr().cast()).unwrap(), row, region, 0) };
        // Core Animation draws with its origin at the bottom left, so the texture's first row is the page's last.
        let mut flipped = vec![0u8; pixels.len()];
        for (to, from) in flipped.chunks_exact_mut(row).zip(pixels.chunks_exact(row).rev()) {
            to.copy_from_slice(from);
        }
        Ok(flipped)
    }

    pub fn size(&self) -> (usize, usize) {
        (self.width, self.height)
    }
}

/// A compositor the size of `view`'s page in pixels.
pub fn compositor_for(view: &WKWebView) -> Result<Compositor, String> {
    let scale = page_scale(view);
    let size = view.bounds().size;
    Compositor::new((size.width * scale).round() as usize, (size.height * scale).round() as usize)
}

/// `view`'s layers as the compositor draws them now, as a PNG.
fn composite_png(view: &WKWebView) -> Result<Vec<u8>, String> {
    let compositor = compositor_for(view)?;
    let pixels = compositor.draw(view)?;
    let (width, height) = compositor.size();
    bgra_png(pixels, width, height)
}

/// Rows of premultiplied BGRA pixels as a PNG.
pub fn bgra_png(mut pixels: Vec<u8>, width: usize, height: usize) -> Result<Vec<u8>, String> {
    for p in pixels.chunks_exact_mut(4) {
        let a = u32::from(p[3]);
        let unpremultiply = |c: u8| (u32::from(c) * 255 + a / 2).checked_div(a).map_or(0, |v| v.min(255) as u8);
        let (b, g, r) = (p[0], p[1], p[2]);
        p[0] = unpremultiply(r);
        p[1] = unpremultiply(g);
        p[2] = unpremultiply(b);
    }
    let image = image::RgbaImage::from_raw(width as u32, height as u32, pixels).ok_or("the picture has the wrong size")?;
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image).write_to(&mut png, image::ImageFormat::Png).map_err(|e| format!("the picture could not be encoded as a PNG ({e})"))?;
    Ok(png.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_turns_premultiplied_bgra_into_rgba() {
        // One opaque orange pixel and one half-covered white one.
        let png = bgra_png(vec![0x00, 0x80, 0xff, 0xff, 0x80, 0x80, 0x80, 0x80], 2, 1).unwrap();
        let image = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(image.get_pixel(0, 0).0, [0xff, 0x80, 0x00, 0xff]);
        assert_eq!(image.get_pixel(1, 0).0, [0xff, 0xff, 0xff, 0x80]);
    }
}
