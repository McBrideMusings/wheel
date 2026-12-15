//! `wheel pane record` on a browser pane: the web view's own snapshots taken back to back for a
//! number of seconds, or with `--composite` its layers as the compositor draws them (`capture.rs`),
//! written to an H.264 QuickTime movie, each frame stamped with the time it was taken, so the movie
//! plays at the real speed. A movie whose every frame is one solid colour is refused: the page drew
//! nothing. No Screen Recording permission is involved.
use dispatch2::MainThreadBound;
use objc2::{AnyThread as _, Message as _, rc::Retained, runtime::AnyObject};
use objc2_app_kit::NSImage;
use objc2_av_foundation::{
    AVAssetWriter, AVAssetWriterInput, AVAssetWriterInputPixelBufferAdaptor, AVAssetWriterStatus, AVFileTypeQuickTimeMovie, AVMediaTypeVideo,
    AVVideoCodecKey, AVVideoCodecTypeH264, AVVideoHeightKey, AVVideoWidthKey,
};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGBitmapContextCreate, CGImageByteOrderInfo, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo};
use objc2_core_media::CMTime;
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
    CVPixelBufferPool, CVPixelBufferUnlockBaseAddress, kCVPixelBufferHeightKey, kCVPixelBufferPixelFormatTypeKey,
    kCVPixelBufferWidthKey, kCVPixelFormatType_32BGRA,
};
use objc2_foundation::{NSDictionary, NSNumber, NSPoint, NSString, NSURL};
use objc2_web_kit::WKSnapshotConfiguration;
use wheel_webkit::{Film, WKWebView};
use std::{cell::RefCell, path::PathBuf, ptr::NonNull, rc::Rc, time::Instant};

pub type Done = Box<dyn FnOnce(Result<Film, String>)>;

/// An H.264 QuickTime file being written: each frame is stamped with the time it arrives, so the
/// movie plays at the real speed.
pub struct Sink {
    writer: Retained<AVAssetWriter>,
    input: Retained<AVAssetWriterInput>,
    adaptor: Retained<AVAssetWriterInputPixelBufferAdaptor>,
    path: PathBuf,
    width: usize,
    height: usize,
    start: Instant,
    frames: u64,
    last_millis: i64,
    /// Whether a frame written so far held more than one colour, or two frames were different single
    /// colours; else the one colour every frame was.
    drawn: bool,
    solid: Option<[u8; 3]>,
    /// Set once `finish` took over, so dropping the sink afterwards leaves the finished writer alone.
    finishing: bool,
}

impl Drop for Sink {
    fn drop(&mut self) {
        // A sink dropped before it finished leaves the writer mid-file: cancelling stops it before the file goes.
        if !self.finishing {
            unsafe { self.writer.cancelWriting() };
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

struct Recording {
    view: Retained<WKWebView>,
    sink: Option<Sink>,
    seconds: f64,
    done: Option<Done>,
    /// Draws each frame from the compositor's layers; None takes WebKit's snapshots.
    compositor: Option<super::capture::Compositor>,
}

fn ns_key(key: &objc2_core_foundation::CFString) -> &NSString {
    // SAFETY: a CFString is toll-free bridged to NSString.
    unsafe { &*(key as *const objc2_core_foundation::CFString).cast::<NSString>() }
}

fn dictionary(pairs: &[(&NSString, &AnyObject)]) -> Retained<NSDictionary<NSString, AnyObject>> {
    let (keys, values): (Vec<&NSString>, Vec<&AnyObject>) = pairs.iter().copied().unzip();
    NSDictionary::from_slices(&keys, &values)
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
        let started = super::capture::compositor_for(&view).and_then(|c| {
            let (width, height) = c.size();
            Sink::open(width, height).map(|sink| (c, sink))
        });
        match started {
            Ok((compositor, sink)) => {
                let recording = Recording { view, sink: Some(sink), seconds, done: Some(Box::new(done)), compositor: Some(compositor) };
                composite_next(Rc::new(RefCell::new(recording)));
            }
            Err(message) => done(Err(message)),
        }
        return;
    }
    let view2 = view.clone();
    frame(&view, move |first| match first.and_then(|image| Sink::open(CGImage::width(Some(&image)), CGImage::height(Some(&image))).map(|s| (s, image))) {
        Ok((sink, image)) => {
            let recording = Rc::new(RefCell::new(Recording { view: view2, sink: Some(sink), seconds, done: Some(Box::new(done)), compositor: None }));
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
        r.sink.as_ref().is_none_or(|s| s.progress().1 as f64 >= r.seconds * 1000.)
    };
    if up {
        return finish(recording);
    }
    let failed = {
        let mut r = recording.borrow_mut();
        let Recording { view, sink, compositor, .. } = &mut *r;
        match (compositor.as_ref(), sink.as_mut()) {
            (Some(c), Some(sink)) => {
                let (width, height) = c.size();
                c.draw(view).and_then(|pixels| sink.append_bgra(&pixels, width, height)).err()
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

impl Sink {
    /// A movie file for frames of `width` x `height` pixels (both made even, as H.264 needs).
    pub fn open(width: usize, height: usize) -> Result<Sink, String> {
        let (width, height) = (width & !1, height & !1);
        if width == 0 || height == 0 {
            return Err("the pane has no size".into());
        }
        let path = std::env::temp_dir().join(format!("wheel-record-{}.mov", uuid::Uuid::new_v4()));
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        let file_type = unsafe { AVFileTypeQuickTimeMovie }.ok_or("no QuickTime file type")?;
        let writer = unsafe { AVAssetWriter::initWithURL_fileType_error(AVAssetWriter::alloc(), &url, file_type) }.map_err(|e| e.localizedDescription().to_string())?;
        let (w, h) = (NSNumber::new_usize(width), NSNumber::new_usize(height));
        let settings = unsafe {
            dictionary(&[
                (AVVideoCodecKey.unwrap(), AVVideoCodecTypeH264.unwrap()),
                (AVVideoWidthKey.unwrap(), &w),
                (AVVideoHeightKey.unwrap(), &h),
            ])
        };
        let media = unsafe { AVMediaTypeVideo }.ok_or("no video media type")?;
        let input = unsafe { AVAssetWriterInput::assetWriterInputWithMediaType_outputSettings(media, Some(&settings)) };
        unsafe { input.setExpectsMediaDataInRealTime(true) };
        let format = NSNumber::new_u32(kCVPixelFormatType_32BGRA);
        let attributes = unsafe {
            dictionary(&[(ns_key(kCVPixelBufferPixelFormatTypeKey), &format), (ns_key(kCVPixelBufferWidthKey), &w), (ns_key(kCVPixelBufferHeightKey), &h)])
        };
        let adaptor = unsafe { AVAssetWriterInputPixelBufferAdaptor::assetWriterInputPixelBufferAdaptorWithAssetWriterInput_sourcePixelBufferAttributes(&input, Some(&attributes)) };
        unsafe { writer.addInput(&input) };
        if !unsafe { writer.startWriting() } {
            let _ = std::fs::remove_file(&path);
            return Err(unsafe { writer.error() }.map_or("the movie file could not be started".into(), |e| e.localizedDescription().to_string()));
        }
        unsafe { writer.startSessionAtSourceTime(CMTime::new(0, 1000)) };
        Ok(Sink { writer, input, adaptor, path, width, height, start: Instant::now(), frames: 0, last_millis: -1, drawn: false, solid: None, finishing: false })
    }

    /// Write a frame drawn by `fill` (given the buffer's first byte and its row length) as the
    /// picture at this moment. A frame in the same millisecond as the last, or one the writer is
    /// not ready for, is dropped.
    fn append(&mut self, fill: impl FnOnce(*mut u8, usize)) -> Result<(), String> {
        let millis = self.start.elapsed().as_millis() as i64;
        if millis <= self.last_millis || !unsafe { self.input.isReadyForMoreMediaData() } {
            return Ok(());
        }
        let (width, height) = (self.width, self.height);
        let mut colour = None;
        let Some(buffer) = self.pixel_buffer(|base, stride| {
            fill(base, stride);
            // SAFETY: the buffer is `height` rows of `stride` bytes, locked for the whole call.
            colour = one_colour(unsafe { std::slice::from_raw_parts(base, stride * height) }, stride, width, height);
        }) else {
            return Ok(());
        };
        if !unsafe { self.adaptor.appendPixelBuffer_withPresentationTime(&buffer, CMTime::new(millis, 1000)) } {
            return Err(unsafe { self.writer.error() }.map_or("a frame could not be written".into(), |e| e.localizedDescription().to_string()));
        }
        match colour {
            Some(c) if self.solid.is_none_or(|s| s == c) => self.solid = Some(c),
            _ => self.drawn = true,
        }
        self.frames += 1;
        self.last_millis = millis;
        Ok(())
    }

    /// Write a bitmap as the frame at this moment.
    fn append_image(&mut self, image: &CGImage) -> Result<(), String> {
        let (width, height) = (self.width, self.height);
        self.append(|base, stride| {
            let space = CGColorSpace::new_device_rgb();
            let context: Option<CFRetained<CGContext>> = unsafe {
                CGBitmapContextCreate(base.cast(), width, height, 8, stride, space.as_deref(), CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0)
            };
            if let Some(context) = &context {
                CGContext::draw_image(Some(context), CGRect::new(CGPoint::ZERO, CGSize::new(width as f64, height as f64)), Some(image));
            }
        })
    }

    /// Write a frame of tightly packed BGRA pixels, `width` x `height`, cropped or padded with black to the movie's size.
    pub fn append_bgra(&mut self, pixels: &[u8], width: usize, height: usize) -> Result<(), String> {
        let (movie_width, movie_height) = (self.width, self.height);
        self.append(|base, stride| {
            // SAFETY: the buffer is `movie_height` rows of `stride` bytes, locked for the whole call.
            let rows = unsafe { std::slice::from_raw_parts_mut(base, stride * movie_height) };
            let across = movie_width.min(width) * 4;
            for (y, row) in rows.chunks_exact_mut(stride).enumerate() {
                match pixels.get(y * width * 4..).filter(|_| y < height) {
                    Some(source) => {
                        row[..across].copy_from_slice(&source[..across]);
                        row[across..].fill(0);
                    }
                    None => row.fill(0),
                }
            }
        })
    }

    /// The one colour every frame written so far was, when each was a single colour (RGB); None once
    /// a frame drew anything, or before the first.
    pub fn blank(&self) -> Option<[u8; 3]> {
        if self.drawn { None } else { self.solid }
    }

    /// The frames written and the milliseconds since the file was opened.
    pub fn progress(&self) -> (u64, u64) {
        (self.frames, self.start.elapsed().as_millis() as u64)
    }

    /// Close the file and hand `done` the movie, from the main thread once the writer finishes.
    pub fn finish(mut self, done: Done) {
        let total = self.start.elapsed().as_millis() as i64;
        self.finishing = true;
        unsafe {
            self.input.markAsFinished();
            self.writer.endSessionAtSourceTime(CMTime::new(total.max(self.last_millis + 1), 1000));
        }
        let writer = self.writer.clone();
        let cell = RefCell::new(Some((self, done)));
        let block = block2::RcBlock::new(move || {
            let Some((sink, done)) = cell.borrow_mut().take() else { return };
            let outcome = if unsafe { sink.writer.status() } == AVAssetWriterStatus::Completed {
                std::fs::read(&sink.path).map(|mov| Film { mov, frames: sink.frames, millis: total as u64 }).map_err(|e| e.to_string())
            } else {
                Err(unsafe { sink.writer.error() }.map_or("the movie file could not be finished".into(), |e| e.localizedDescription().to_string()))
            };
            drop(sink);
            done(outcome);
        });
        // The writer finishes on a queue of its own; the answer is sent from the main thread, where the sink lives.
        let finished = std::sync::Mutex::new(Some(MainThreadBound::new(block, super::main_thread())));
        let block = block2::RcBlock::new(move || {
            if let Some(bound) = finished.lock().unwrap().take() {
                dispatch2::DispatchQueue::main().exec_async(move || {
                    let mtm = objc2::MainThreadMarker::new().expect("the main queue runs on the main thread");
                    bound.get(mtm).call(());
                });
            }
        });
        unsafe { writer.finishWritingWithCompletionHandler(&block) };
    }

    /// A fresh BGRA pixel buffer from the adaptor's pool, drawn by `fill`.
    fn pixel_buffer(&self, fill: impl FnOnce(*mut u8, usize)) -> Option<CFRetained<CVPixelBuffer>> {
        let pool = unsafe { self.adaptor.pixelBufferPool() }?;
        let mut buffer: *mut CVPixelBuffer = std::ptr::null_mut();
        unsafe { CVPixelBufferPool::create_pixel_buffer(None, &pool, NonNull::from(&mut buffer)) };
        let buffer = unsafe { CFRetained::from_raw(NonNull::new(buffer)?) };
        unsafe { CVPixelBufferLockBaseAddress(&buffer, CVPixelBufferLockFlags(0)) };
        let base = CVPixelBufferGetBaseAddress(&buffer).cast::<u8>();
        let drawn = !base.is_null();
        if drawn {
            fill(base, CVPixelBufferGetBytesPerRow(&buffer));
        }
        unsafe { CVPixelBufferUnlockBaseAddress(&buffer, CVPixelBufferLockFlags(0)) };
        drawn.then_some(buffer)
    }
}

/// Write the frame at this moment, then take the next, until the time is up.
fn next(recording: Rc<RefCell<Recording>>, image: Retained<CGImage>) {
    let up = {
        let r = recording.borrow();
        r.sink.as_ref().is_none_or(|s| s.progress().1 as f64 >= r.seconds * 1000.)
    };
    if up {
        return finish(recording);
    }
    let failed = {
        let mut r = recording.borrow_mut();
        r.sink.as_mut().and_then(|s| s.append_image(&image).err())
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
    let (sink, done) = {
        let mut r = recording.borrow_mut();
        (r.sink.take(), r.done.take())
    };
    let (Some(sink), Some(done)) = (sink, done) else { return };
    // A movie of one colour is the page's background with nothing drawn on it: never a success.
    if let Some([r, g, b]) = sink.blank() {
        let frames = sink.frames;
        drop(sink);
        return done(Err(format!("every one of the {frames} frames was one solid colour (RGB {r},{g},{b}): the page drew nothing")));
    }
    sink.finish(done);
}

/// The colour of a BGRA frame `width` x `height` (`stride` bytes a row) when every pixel is that one
/// colour (RGB); None at the first pixel that differs.
fn one_colour(pixels: &[u8], stride: usize, width: usize, height: usize) -> Option<[u8; 3]> {
    let first: [u8; 3] = pixels.get(..3)?.try_into().ok()?;
    for y in 0..height {
        let row = pixels.get(y * stride..y * stride + width * 4)?;
        if row.chunks_exact(4).any(|p| p[..3] != first) {
            return None;
        }
    }
    Some([first[2], first[1], first[0]])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_one_colour_only_when_every_pixel_matches() {
        let (width, height, stride) = (200, 100, 200 * 4 + 16);
        let mut pixels = vec![0u8; stride * height];
        for y in 0..height {
            for x in 0..width {
                pixels[y * stride + x * 4..y * stride + x * 4 + 4].copy_from_slice(&[54, 41, 45, 255]);
            }
        }
        assert_eq!(one_colour(&pixels, stride, width, height), Some([45, 41, 54]), "the page's background alone");
        // The row padding past `width` is not part of the frame.
        pixels[stride - 1] = 7;
        assert_eq!(one_colour(&pixels, stride, width, height), Some([45, 41, 54]));
        // One pixel inside the frame, between any grid a sampler would use: a one-pixel line drawn.
        let (x, y) = (101, 51);
        pixels[y * stride + x * 4] = 0;
        assert_eq!(one_colour(&pixels, stride, width, height), None);
    }
}
