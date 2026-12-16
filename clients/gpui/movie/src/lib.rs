//! An MP4 (H.264) movie made from a recording's frames, with no platform code: `openh264` encodes on
//! a thread of its own and each frame is stamped with the time it arrived, so the movie plays at the
//! real speed.
use mp4::{AvcConfig, Bytes, MediaConfig, Mp4Config, Mp4Sample, Mp4Writer, TrackConfig, TrackType};
use openh264::encoder::{BitRate, Encoder, EncoderConfig, FrameRate, RateControlMode, UsageType, VuiConfig};
use openh264::formats::{BgraSliceU8, RgbaSliceU8, YUVBuffer};
use std::io::Cursor;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread::JoinHandle;
use std::time::Instant;

/// The largest frame the encoder takes; a bigger one is halved.
const MAX_WIDTH: usize = 3840;
const MAX_HEIGHT: usize = 2160;
/// Frames waiting for the encoder before `push` drops one.
const QUEUE: usize = 4;
const TRACK: u32 = 1;

/// What a finished movie holds.
#[derive(Debug)]
pub struct Finished {
    pub mp4: Vec<u8>,
    pub frames: u64,
    pub millis: u64,
    /// The one colour (RGB) every frame was, when none drew anything else.
    pub blank: Option<[u8; 3]>,
}

enum Order {
    Rgba,
    Bgra,
}

struct Frame {
    pixels: Vec<u8>,
    width: usize,
    height: usize,
    order: Order,
    millis: u64,
}

/// A movie being made. Dropping it without `finish` throws it away.
pub struct Movie {
    start: Instant,
    frames: SyncSender<Frame>,
    encoder: JoinHandle<Result<(Writing, Receiver<Frame>), String>>,
}

impl Movie {
    pub fn new() -> Movie {
        let (frames, waiting) = sync_channel::<Frame>(QUEUE);
        let encoder = std::thread::spawn(move || {
            let mut writing = Writing::default();
            for frame in waiting.iter() {
                writing.add(frame)?;
            }
            Ok((writing, waiting))
        });
        Movie { start: Instant::now(), frames, encoder }
    }

    /// The milliseconds since the movie was started.
    pub fn millis(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    /// Add tightly packed RGBA pixels as the picture at this moment; never blocks, and drops the
    /// frame when the encoder is behind. An error means the encoder stopped: `finish` says why.
    pub fn push_rgba(&self, pixels: Vec<u8>, width: usize, height: usize) -> Result<(), String> {
        self.push(Frame { pixels, width, height, order: Order::Rgba, millis: self.millis() })
    }

    /// `push_rgba` for BGRA pixels.
    pub fn push_bgra(&self, pixels: Vec<u8>, width: usize, height: usize) -> Result<(), String> {
        self.push(Frame { pixels, width, height, order: Order::Bgra, millis: self.millis() })
    }

    fn push(&self, frame: Frame) -> Result<(), String> {
        match self.frames.try_send(frame) {
            Err(std::sync::mpsc::TrySendError::Disconnected(_)) => Err("the movie's encoder stopped".into()),
            _ => Ok(()),
        }
    }

    /// Encode what is waiting and close the movie, ending it now. Blocks: call it off the main thread.
    pub fn finish(self) -> Result<Finished, String> {
        let millis = self.millis();
        self.end(millis)
    }

    fn end(self, millis: u64) -> Result<Finished, String> {
        drop(self.frames);
        let (writing, _) = self.encoder.join().map_err(|_| "the movie's encoder crashed".to_owned())??;
        writing.close(millis)
    }
}

impl Default for Movie {
    fn default() -> Self {
        Movie::new()
    }
}

#[derive(Default)]
struct Writing {
    encoder: Option<Encoder>,
    writer: Option<Mp4Writer<Cursor<Vec<u8>>>>,
    /// The movie's frame size, set by the first frame.
    size: Option<(usize, usize)>,
    /// The last encoded picture: its length is known when the next arrives.
    held: Option<(Vec<u8>, bool, u64)>,
    first: Option<u64>,
    frames: u64,
    drawn: bool,
    solid: Option<[u8; 3]>,
}

impl Writing {
    fn add(&mut self, frame: Frame) -> Result<(), String> {
        if self.held.as_ref().is_some_and(|h| frame.millis <= h.2) {
            return Ok(());
        }
        let Frame { mut pixels, mut width, mut height, order, millis } = frame;
        if pixels.len() < width * height * 4 {
            return Err("a frame is shorter than its size".into());
        }
        while width > MAX_WIDTH || height > MAX_HEIGHT {
            (pixels, width, height) = halve(&pixels, width, height);
        }
        // H.264 needs even sides; the first frame fixes them, and later ones are cropped or padded.
        let (movie_width, movie_height) = *self.size.get_or_insert((width & !1, height & !1));
        if movie_width == 0 || movie_height == 0 {
            return Err("the pane has no size".into());
        }
        if (width, height) != (movie_width, movie_height) {
            pixels = fit(&pixels, width, height, movie_width, movie_height);
        }
        match one_colour(&pixels) {
            Some(c) => {
                let c = match order {
                    Order::Rgba => c,
                    Order::Bgra => [c[2], c[1], c[0]],
                };
                if self.solid.is_none_or(|s| s == c) {
                    self.solid = Some(c);
                } else {
                    self.drawn = true;
                }
            }
            None => self.drawn = true,
        }
        let mut yuv = YUVBuffer::new(movie_width, movie_height);
        match order {
            Order::Rgba => yuv.read_rgba8(RgbaSliceU8::new(&pixels, (movie_width, movie_height))),
            Order::Bgra => yuv.read_bgra8(BgraSliceU8::new(&pixels, (movie_width, movie_height))),
        }
        let encoder = match &mut self.encoder {
            Some(encoder) => encoder,
            none => {
                // Screen content at a quality that keeps small text readable.
                let config = EncoderConfig::new()
                    .usage_type(UsageType::ScreenContentRealTime)
                    .rate_control_mode(RateControlMode::Quality)
                    .bitrate(BitRate::from_bps(8_000_000))
                    .max_frame_rate(FrameRate::from_hz(60.))
                    .skip_frames(false)
                    // The conversion to YUV is BT.601 limited range; the stream says so, or players guess.
                    .vui(VuiConfig::bt601());
                let api = openh264::OpenH264API::from_source();
                none.insert(Encoder::with_api_config(api, config).map_err(|e| format!("the encoder could not start ({e})"))?)
            }
        };
        let encoded = encoder.encode(&yuv).map_err(|e| format!("a frame could not be encoded ({e})"))?;
        let (mut sample, mut sps, mut pps, mut key) = (Vec::new(), None, None, false);
        for layer in (0..encoded.num_layers()).filter_map(|i| encoded.layer(i)) {
            for nal in (0..layer.nal_count()).filter_map(|i| layer.nal_unit(i)) {
                let nal = without_start_code(nal);
                match nal.first().map(|b| b & 0x1f) {
                    Some(7) => sps = Some(nal.to_vec()),
                    Some(8) => pps = Some(nal.to_vec()),
                    Some(kind) => {
                        key |= kind == 5;
                        sample.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                        sample.extend_from_slice(nal);
                    }
                    None => {}
                }
            }
        }
        if sample.is_empty() {
            return Ok(());
        }
        if self.writer.is_none() {
            let (Some(seq_param_set), Some(pic_param_set)) = (sps, pps) else { return Err("the encoder's first frame carried no parameter sets".into()) };
            self.writer = Some(start(movie_width, movie_height, seq_param_set, pic_param_set)?);
        }
        self.write_held(millis)?;
        self.first.get_or_insert(millis);
        self.held = Some((sample, key, millis));
        self.frames += 1;
        Ok(())
    }

    /// Write the held picture as lasting until `until`.
    fn write_held(&mut self, until: u64) -> Result<(), String> {
        let (Some((sample, is_sync, at)), Some(writer), Some(first)) = (self.held.take(), self.writer.as_mut(), self.first) else { return Ok(()) };
        let sample = Mp4Sample { start_time: at - first, duration: until.saturating_sub(at).max(1) as u32, rendering_offset: 0, is_sync, bytes: Bytes::from(sample) };
        writer.write_sample(TRACK, &sample).map_err(|e| format!("a frame could not be written ({e})"))
    }

    fn close(mut self, millis: u64) -> Result<Finished, String> {
        self.write_held(millis)?;
        let mut writer = self.writer.ok_or("it drew no frame")?;
        writer.write_end().map_err(|e| format!("the movie could not be finished ({e})"))?;
        let blank = if self.drawn { None } else { self.solid };
        Ok(Finished { mp4: writer.into_writer().into_inner(), frames: self.frames, millis, blank })
    }
}

fn start(width: usize, height: usize, seq_param_set: Vec<u8>, pic_param_set: Vec<u8>) -> Result<Mp4Writer<Cursor<Vec<u8>>>, String> {
    let brand = |name: &str| name.parse().map_err(|e| format!("the movie could not be started ({e})"));
    let config = Mp4Config { major_brand: brand("isom")?, minor_version: 512, compatible_brands: vec![brand("isom")?, brand("iso2")?, brand("avc1")?, brand("mp41")?], timescale: 1000 };
    let mut writer = Mp4Writer::write_start(Cursor::new(Vec::new()), &config).map_err(|e| format!("the movie could not be started ({e})"))?;
    let track = TrackConfig {
        track_type: TrackType::Video,
        timescale: 1000,
        language: "und".into(),
        media_conf: MediaConfig::AvcConfig(AvcConfig { width: width as u16, height: height as u16, seq_param_set, pic_param_set }),
    };
    writer.add_track(&track).map_err(|e| format!("the movie could not be started ({e})"))?;
    Ok(writer)
}

fn without_start_code(nal: &[u8]) -> &[u8] {
    match nal {
        [0, 0, 0, 1, rest @ ..] | [0, 0, 1, rest @ ..] => rest,
        _ => nal,
    }
}

/// Half the size on each side, every other pixel of every other row averaged with its neighbours.
fn halve(pixels: &[u8], width: usize, height: usize) -> (Vec<u8>, usize, usize) {
    let (w, h) = (width / 2, height / 2);
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let at = (y * 2 * width + x * 2) * 4;
            for c in 0..4 {
                let sum: u32 = [at, at + 4, at + width * 4, at + width * 4 + 4].iter().map(|&i| u32::from(pixels[i + c])).sum();
                out.push((sum / 4) as u8);
            }
        }
    }
    (out, w, h)
}

/// `pixels` cropped, or padded with black, to `to_width` x `to_height`.
fn fit(pixels: &[u8], width: usize, height: usize, to_width: usize, to_height: usize) -> Vec<u8> {
    let mut out = vec![0; to_width * to_height * 4];
    let across = width.min(to_width) * 4;
    for y in 0..height.min(to_height) {
        out[y * to_width * 4..][..across].copy_from_slice(&pixels[y * width * 4..][..across]);
    }
    out
}

/// The first three bytes of every pixel when they are the same in all of them.
fn one_colour(pixels: &[u8]) -> Option<[u8; 3]> {
    let first: [u8; 3] = pixels.get(..3)?.try_into().ok()?;
    pixels.chunks_exact(4).all(|p| p[..3] == first).then_some(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(value: u8, width: usize, height: usize, millis: u64) -> Frame {
        let mut pixels = vec![value; width * height * 4];
        pixels[0] = value.wrapping_add(90);
        Frame { pixels, width, height, order: Order::Rgba, millis }
    }

    #[test]
    fn frames_become_an_mp4_that_plays_at_the_times_they_arrived() {
        let movie = Movie::new();
        for (i, millis) in [0, 100, 400].into_iter().enumerate() {
            // The odd width is cut to an even one; the last frame is another size and is fitted.
            let (w, h) = if i == 2 { (200, 100) } else { (161, 120) };
            movie.frames.send(frame(40 * i as u8, w, h, millis)).unwrap();
        }
        let done = movie.end(1000).unwrap();
        assert_eq!((done.frames, done.millis, done.blank), (3, 1000, None));
        let size = done.mp4.len() as u64;
        let mut read = mp4::Mp4Reader::read_header(Cursor::new(done.mp4), size).unwrap();
        let track = &read.tracks()[&TRACK];
        assert_eq!((track.width(), track.height(), track.sample_count()), (160, 120, 3));
        let durations: Vec<u32> = (1..=3).map(|n| read.read_sample(TRACK, n).unwrap().unwrap().duration).collect();
        assert_eq!(durations, [100, 300, 600]);
    }

    #[test]
    fn one_solid_colour_is_reported_and_nothing_drawn_is_an_error() {
        let movie = Movie::new();
        movie.push_bgra([54, 41, 45, 255].repeat(64 * 64), 64, 64).unwrap();
        assert_eq!(movie.finish().unwrap().blank, Some([45, 41, 54]));
        assert_eq!(Movie::new().finish().unwrap_err(), "it drew no frame");
    }
}
