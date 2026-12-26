//! Whether the person sounds finished (voice mode): Pipecat's Smart Turn v3.2, which reads the
//! last eight seconds of a turn's audio as Whisper's log-mel features, run by tract. The model is
//! the 32 MB float one: tract's arithmetic on the 8 MB int8 one drifts far enough to flip verdicts.
use rustfft::{FftPlanner, num_complex::Complex};
use std::path::Path;
use tract_onnx::prelude::*;


const N_FFT: usize = 400;
const HOP: usize = 160;
const MELS: usize = 80;
const SAMPLES: usize = 8 * 16_000;
const FRAMES: usize = SAMPLES / HOP;
const BINS: usize = N_FFT / 2 + 1;

/// Slaney's mel scale: linear to 1 kHz, logarithmic above.
fn mel(hz: f64) -> f64 {
    if hz < 1000. { hz * 3. / 200. } else { 15. + (hz / 1000.).ln() * 27. / 6.4f64.ln() }
}

fn hz(mel: f64) -> f64 {
    if mel < 15. { mel * 200. / 3. } else { 1000. * ((mel - 15.) * 6.4f64.ln() / 27.).exp() }
}

fn filters() -> Vec<[f64; BINS]> {
    let top = mel(8000.);
    let points: Vec<f64> = (0..MELS + 2).map(|i| hz(top * i as f64 / (MELS + 1) as f64)).collect();
    points
        .windows(3)
        .map(|p| {
            std::array::from_fn(|bin| {
                let f = bin as f64 * 16_000. / N_FFT as f64;
                let up = (f - p[0]) / (p[1] - p[0]);
                let down = (p[2] - f) / (p[2] - p[1]);
                up.min(down).max(0.) * 2. / (p[2] - p[0])
            })
        })
        .collect()
}

/// Whisper's log-mel features of the last eight seconds of `audio`, `MELS` rows of `FRAMES`.
fn features(audio: &[f32]) -> Vec<f32> {
    let tail = &audio[audio.len().saturating_sub(SAMPLES)..];
    let mut wave = vec![0f64; SAMPLES - tail.len()];
    wave.extend(tail.iter().map(|&s| s as f64));
    let mean = wave.iter().sum::<f64>() / SAMPLES as f64;
    let var = wave.iter().map(|s| (s - mean).powi(2)).sum::<f64>() / SAMPLES as f64;
    let scale = (var + 1e-7).sqrt();
    wave.iter_mut().for_each(|s| *s = (*s - mean) / scale);
    // Reflected at both ends, so frame `i` is centred on sample `i * HOP`.
    let half = N_FFT / 2;
    let padded: Vec<f64> = (0..SAMPLES + N_FFT)
        .map(|i| {
            let at = i as isize - half as isize;
            let at = if at < 0 { -at } else if at >= SAMPLES as isize { 2 * (SAMPLES as isize - 1) - at } else { at };
            wave[at as usize]
        })
        .collect();
    let window: Vec<f64> = (0..N_FFT).map(|i| 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / N_FFT as f64).cos()).collect();
    let fft = FftPlanner::<f64>::new().plan_fft_forward(N_FFT);
    let filters = filters();
    let mut out = vec![0f32; MELS * FRAMES];
    let mut buffer = vec![Complex::default(); N_FFT];
    for frame in 0..FRAMES {
        for (i, b) in buffer.iter_mut().enumerate() {
            *b = Complex::new(padded[frame * HOP + i] * window[i], 0.);
        }
        fft.process(&mut buffer);
        for (row, filter) in filters.iter().enumerate() {
            let energy: f64 = filter.iter().zip(&buffer).map(|(w, c)| w * c.norm_sqr()).sum();
            out[row * FRAMES + frame] = energy.max(1e-10).log10() as f32;
        }
    }
    let floor = out.iter().copied().fold(f32::MIN, f32::max) - 8.;
    out.iter_mut().for_each(|v| *v = (v.max(floor) + 4.) / 4.);
    out
}

pub struct TurnModel(std::sync::Arc<TypedRunnableModel>);

impl TurnModel {
    pub fn load(path: &Path) -> Result<Self, String> {
        let load = || -> TractResult<_> {
            tract_onnx::onnx()
                .with_ignore_value_info(true)
                .with_ignore_output_shapes(true)
                .model_for_path(path)?
                .with_input_fact(0, f32::fact([1, MELS, FRAMES]).into())?
                .into_optimized()?
                .into_runnable()
        };
        load().map(TurnModel).map_err(|e| e.to_string())
    }

    /// How sure the model is that `audio` (16 kHz) ends a finished turn, `0..=1`.
    pub fn finished(&self, audio: &[f32]) -> Result<f32, String> {
        let run = || -> TractResult<f32> {
            let input: Tensor = tract_ndarray::Array3::from_shape_vec((1, MELS, FRAMES), features(audio))?.into();
            let out = self.0.run(tvec!(input.into()))?;
            Ok(out[0].try_as_plain_ram()?.as_slice::<f32>()?[0])
        };
        run().map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Against `transformers`' `WhisperFeatureExtractor(chunk_length=8)` on the same second of two
    /// tones, which the model was trained on.
    #[test]
    fn features_are_whispers() {
        let tone = |n: usize| {
            let t = std::f64::consts::TAU * n as f64 / 16_000.;
            (0.5 * (t * 440.).sin() + 0.25 * (t * 3000. * (1. + n as f64 / 32_000.)).sin()) as f32
        };
        let got = features(&(0..16_000).map(tone).collect::<Vec<_>>());
        for (row, frame, want) in [(0, 0, -0.1345), (10, 700, 1.6959), (40, 799, 0.3825), (79, 710, -0.1345), (11, 798, 1.8655)] {
            let got = got[row * FRAMES + frame];
            assert!((got - want).abs() < 0.001, "row {row} frame {frame}: {got}, want {want}");
        }
    }
}
