//! `wheel pane record` on a browser pane: the web view's own snapshots taken back to back for a
//! number of seconds, or with `--composite` its layers as the compositor draws them (`capture.rs`),
//! written to an MP4 movie (`wheel-movie`). A movie whose every frame is one solid colour is refused:
//! the page drew nothing. No Screen Recording permission is involved.
use dispatch2::MainThreadBound;
use objc2::{Message as _, rc::Retained};
use objc2_app_kit::NSImage;
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo, CGImageByteOrderInfo};
use objc2_foundation::{NSNumber, NSPoint};
use objc2_web_kit::WKSnapshotConfiguration;
use wheel_movie::Movie;
use wheel_webkit::{Film, WKWebView};
use std::{cell::RefCell, rc::Rc};

pub type Done = Box<dyn FnOnce(Result<Film, String>)>;

struct Recording {
    view: Retained<WKWebView>,
    movie: Option<Movie>,
    seconds: f64,
    done: Option<Done>,
    /// Draws each frame from the compositor's layers; None takes WebKit's snapshots.
    compositor: Option<super::capture::Compositor>,
}

/// One snapshot of the page at its own width in points.
fn frame(view: &WKWebView, done: impl FnOnce(Result<Retained<CGImage>, String>) + 'static) {
    let configuration = unsafe { WKSnapshotConfiguration::new(super::main_thread()) };
    unsafe { configuration.setSnapshotWidth(Some(&NSNumber::new_f64(view.bounds().size.width))) };
    wheel_webkit::snapshot_now(view, Some(&configuration), move |r| {
        done(r.and_then(|image: Retained<NSImage>| {
            let mut rect = objc2_foundation::NSRect::new(NSPoint::ZERO, image.size());
            unsafe { image.CGImageForProposedRect_context_hints(&mut rect, None, None) }.ok_or_else(|| "the snapshot has no bitmap".to_owned())
        }))
    });
}

/// Record `view` for `seconds`, from WebKit's snapshots or with `composite` from the compositor's
/// layers; `done` gets the movie or why it failed.
pub fn record(view: &WKWebView, seconds: f64, composite: bool, done: impl FnOnce(Result<Film, String>) + 'static) {
    let view = view.retain();
    if composite {
        match super::capture::compositor_for(&view) {
            Ok(compositor) => {
                let recording = Recording { view, movie: Some(Movie::new()), seconds, done: Some(Box::new(done)), compositor: Some(compositor) };
                composite_next(Rc::new(RefCell::new(recording)));
            }
            Err(message) => done(Err(message)),
        }
        return;
    }
    let view2 = view.clone();
    frame(&view, move |first| match first {
        Ok(image) => {
            let recording = Rc::new(RefCell::new(Recording { view: view2, movie: Some(Movie::new()), seconds, done: Some(Box::new(done)), compositor: None }));
            next(recording, image);
        }
        Err(message) => done(Err(message)),
    });
}

/// How long the compositor's recording waits between frames: 60 a second, with the main run loop
/// free between them, so WebKit's layer changes are committed.
const COMPOSITE_FRAME: std::time::Duration = std::time::Duration::from_micros(16_667);

/// Draw and write the compositor's frame at this moment, then the next, until the time is up.
fn composite_next(recording: Rc<RefCell<Recording>>) {
    let up = {
        let r = recording.borrow();
        r.movie.as_ref().is_none_or(|m| m.millis() as f64 >= r.seconds * 1000.)
    };
    if up {
        return finish(recording);
    }
    let failed = {
        let mut r = recording.borrow_mut();
        let Recording { view, movie, compositor, .. } = &mut *r;
        match (compositor.as_ref(), movie.as_ref()) {
            (Some(c), Some(movie)) => {
                let (width, height) = c.size();
                c.draw(view).and_then(|pixels| movie.push_bgra(pixels, width, height)).err()
            }
            _ => Some("the recording stopped".to_owned()),
        }
    };
    if let Some(message) = failed {
        let done = recording.borrow_mut().done.take();
        if let Some(done) = done {
            done(Err(message));
        }
        return;
    }
    let bound = MainThreadBound::new(recording, super::main_thread());
    let when = dispatch2::DispatchTime::try_from(COMPOSITE_FRAME).unwrap_or(dispatch2::DispatchTime::NOW);
    let _ = dispatch2::DispatchQueue::main().after(when, move || {
        let mtm = objc2::MainThreadMarker::new().expect("the main queue runs on the main thread");
        composite_next(bound.into_inner(mtm));
    });
}

/// The snapshot's pixels, tightly packed BGRA, and its size.
fn pixels(image: &CGImage) -> Result<(Vec<u8>, usize, usize), String> {
    let (width, height) = (CGImage::width(Some(image)), CGImage::height(Some(image)));
    let mut pixels = vec![0u8; width * height * 4];
    let space = CGColorSpace::new_device_rgb();
    // SAFETY: the buffer is `height` rows of `width * 4` bytes and outlives the context.
    let context: Option<CFRetained<CGContext>> = unsafe {
        CGBitmapContextCreate(pixels.as_mut_ptr().cast(), width, height, 8, width * 4, space.as_deref(), CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0)
    };
    let context = context.ok_or("the snapshot could not be drawn")?;
    CGContext::draw_image(Some(&context), CGRect::new(CGPoint::ZERO, CGSize::new(width as f64, height as f64)), Some(image));
    drop(context);
    Ok((pixels, width, height))
}

/// The page's picture now, as tightly packed BGRA with its size and how long the main thread
/// spent reading it.
pub fn raw(view: &WKWebView, done: impl FnOnce(Result<(Vec<u8>, usize, usize, std::time::Duration), String>) + 'static) {
    frame(view, move |r| {
        let started = std::time::Instant::now();
        done(r.and_then(|image| pixels(&image)).map(|(p, w, h)| (p, w, h, started.elapsed())))
    });
}

/// Write the frame at this moment, then take the next, until the time is up.
fn next(recording: Rc<RefCell<Recording>>, image: Retained<CGImage>) {
    let up = {
        let r = recording.borrow();
        r.movie.as_ref().is_none_or(|m| m.millis() as f64 >= r.seconds * 1000.)
    };
    if up {
        return finish(recording);
    }
    let failed = {
        let r = recording.borrow();
        r.movie.as_ref().and_then(|m| pixels(&image).and_then(|(p, w, h)| m.push_bgra(p, w, h)).err())
    };
    if let Some(message) = failed {
        let done = recording.borrow_mut().done.take();
        if let Some(done) = done {
            done(Err(message));
        }
        return;
    }
    let view = recording.borrow().view.clone();
    frame(&view, move |r| match r {
        Ok(image) => next(recording, image),
        Err(message) => {
            let done = recording.borrow_mut().done.take();
            if let Some(done) = done {
                done(Err(message));
            }
        }
    });
}

fn finish(recording: Rc<RefCell<Recording>>) {
    let (movie, done) = {
        let mut r = recording.borrow_mut();
        (r.movie.take(), r.done.take())
    };
    let (Some(movie), Some(done)) = (movie, done) else { return };
    // The encoder is waited for off the main thread; the answer goes back to it.
    let done = MainThreadBound::new(done, super::main_thread());
    std::thread::spawn(move || {
        let finished = movie.finish();
        dispatch2::DispatchQueue::main().exec_async(move || {
            let mtm = objc2::MainThreadMarker::new().expect("the main queue runs on the main thread");
            done.into_inner(mtm)(finished.and_then(film));
        });
    });
}

/// A movie of one colour is the page's background with nothing drawn on it: never a success.
fn film(movie: wheel_movie::Finished) -> Result<Film, String> {
    match movie.blank {
        Some([r, g, b]) => Err(format!("every one of the {} frames was one solid colour (RGB {r},{g},{b}): the page drew nothing", movie.frames)),
        None => Ok(Film { movie: movie.mp4, frames: movie.frames, millis: movie.millis }),
    }
}
