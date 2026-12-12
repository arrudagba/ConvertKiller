//! Streaming sample-rate converter: windowed-sinc interpolation with a precomputed
//! polyphase table. Used to bring audio to 48 kHz for the Opus encoder.

use std::f64::consts::PI;

/// Zero crossings of the sinc on each side of the center tap.
const HALF_TAPS: usize = 16;
const TAPS: usize = 2 * HALF_TAPS;
/// Fractional positions in the table; values in between are interpolated linearly.
const PHASES: usize = 256;

pub struct Resampler {
    channels: usize,
    from_rate: u64,
    to_rate: u64,
    /// `(PHASES + 1) * TAPS` filter coefficients.
    table: Vec<f32>,
    /// Interleaved input frames not fully consumed yet, after `HALF_TAPS - 1` frames of
    /// leading silence.
    buffer: Vec<f32>,
    /// Frames removed from the front of `buffer` so far.
    dropped: u64,
    frames_in: u64,
    frames_out: u64,
}

impl Resampler {
    pub fn new(channels: usize, from_rate: u32, to_rate: u32) -> Self {
        let ratio = f64::from(to_rate) / f64::from(from_rate);
        // Cut slightly below the lower Nyquist frequency to leave room for the transition band.
        let cutoff = ratio.min(1.0) * 0.94;
        let mut table = vec![0f32; (PHASES + 1) * TAPS];
        for phase in 0..=PHASES {
            let frac = phase as f64 / PHASES as f64;
            let row = &mut table[phase * TAPS..(phase + 1) * TAPS];
            for (j, tap) in row.iter_mut().enumerate() {
                // Distance from the output point to input sample `floor(t) + j - HALF_TAPS + 1`.
                let d = frac - (j as f64 - HALF_TAPS as f64 + 1.0);
                *tap = (cutoff * sinc(cutoff * d) * blackman_harris(d / HALF_TAPS as f64)) as f32;
            }
            // Normalize so a constant signal keeps its level exactly.
            let sum: f32 = row.iter().sum();
            row.iter_mut().for_each(|t| *t /= sum);
        }
        Self {
            channels,
            from_rate: u64::from(from_rate),
            to_rate: u64::from(to_rate),
            table,
            // Leading silence so the first output frame sits on the first input frame.
            buffer: vec![0.0; (HALF_TAPS - 1) * channels],
            dropped: 0,
            frames_in: 0,
            frames_out: 0,
        }
    }

    /// Resamples interleaved `input`, appending interleaved frames to `out`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        self.frames_in += (input.len() / self.channels) as u64;
        self.buffer.extend_from_slice(input);
        self.run(out, u64::MAX);
    }

    /// Flushes the filter tail. The total output is `round(frames_in * ratio)` frames.
    pub fn finish(&mut self, out: &mut Vec<f32>) {
        let target = (self.frames_in * self.to_rate + self.from_rate / 2) / self.from_rate;
        self.buffer
            .extend(std::iter::repeat_n(0.0, HALF_TAPS * self.channels));
        self.run(out, target);
    }

    fn run(&mut self, out: &mut Vec<f32>, limit: u64) {
        let ch = self.channels;
        let available = self.buffer.len() / ch;
        while self.frames_out < limit {
            // Exact position of this output frame, in input frames: n * from / to.
            let scaled = self.frames_out * self.from_rate;
            let base = (HALF_TAPS as u64 - 1 + scaled / self.to_rate - self.dropped) as usize;
            if base + HALF_TAPS >= available {
                break;
            }
            let fraction = (scaled % self.to_rate) as f64 / self.to_rate as f64 * PHASES as f64;
            let phase = fraction as usize;
            let mix = (fraction - phase as f64) as f32;
            let a = &self.table[phase * TAPS..(phase + 1) * TAPS];
            let b = &self.table[(phase + 1) * TAPS..(phase + 2) * TAPS];
            let mut coefs = [0f32; TAPS];
            for (j, coef) in coefs.iter_mut().enumerate() {
                *coef = a[j] + (b[j] - a[j]) * mix;
            }
            let first = base + 1 - HALF_TAPS;
            let window = &self.buffer[first * ch..(first + TAPS) * ch];
            // Four partial sums per channel let the compiler use SIMD lanes.
            match ch {
                1 => out.push(dot(&coefs, window)),
                2 => {
                    let (mut l, mut r) = ([0f32; 4], [0f32; 4]);
                    for (j, frame) in window.as_chunks::<2>().0.iter().enumerate() {
                        l[j % 4] += coefs[j] * frame[0];
                        r[j % 4] += coefs[j] * frame[1];
                    }
                    out.push((l[0] + l[1]) + (l[2] + l[3]));
                    out.push((r[0] + r[1]) + (r[2] + r[3]));
                }
                _ => {
                    for c in 0..ch {
                        let mut acc = [0f32; 4];
                        for (j, coef) in coefs.iter().enumerate() {
                            acc[j % 4] += coef * window[j * ch + c];
                        }
                        out.push((acc[0] + acc[1]) + (acc[2] + acc[3]));
                    }
                }
            }
            self.frames_out += 1;
        }
        // Drop frames no future output will need.
        let next = HALF_TAPS as u64 - 1 + self.frames_out * self.from_rate / self.to_rate;
        let keep_from = (next
            .saturating_sub(HALF_TAPS as u64 - 1)
            .saturating_sub(self.dropped) as usize)
            .min(available);
        self.buffer.drain(..keep_from * ch);
        self.dropped += keep_from as u64;
    }
}

fn dot(coefs: &[f32; TAPS], samples: &[f32]) -> f32 {
    let mut acc = [0f32; 4];
    for (j, (c, x)) in coefs.iter().zip(samples).enumerate() {
        acc[j % 4] += c * x;
    }
    (acc[0] + acc[1]) + (acc[2] + acc[3])
}

fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-12 {
        1.0
    } else {
        (PI * x).sin() / (PI * x)
    }
}

/// Blackman-Harris window over `x` in `-1..=1` (~-92 dB side lobes).
fn blackman_harris(x: f64) -> f64 {
    if x.abs() >= 1.0 {
        return 0.0;
    }
    let n = (x + 1.0) / 2.0;
    0.35875 - 0.48829 * (2.0 * PI * n).cos() + 0.14128 * (4.0 * PI * n).cos()
        - 0.01168 * (6.0 * PI * n).cos()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f64, rate: u32, frames: usize, channels: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|i| {
                let v = (2.0 * PI * freq * i as f64 / f64::from(rate)).sin() as f32 * 0.5;
                std::iter::repeat_n(v, channels)
            })
            .collect()
    }

    fn resample_in_chunks(
        input: &[f32],
        channels: usize,
        from: u32,
        to: u32,
        chunk: usize,
    ) -> Vec<f32> {
        let mut r = Resampler::new(channels, from, to);
        let mut out = Vec::new();
        for c in input.chunks(chunk * channels) {
            r.process(c, &mut out);
        }
        r.finish(&mut out);
        out
    }

    #[test]
    fn output_length_follows_the_ratio() {
        for (from, to, frames) in [
            (44_100, 48_000, 44_100),
            (22_050, 48_000, 1000),
            (96_000, 48_000, 9601),
        ] {
            let out = resample_in_chunks(&sine(440.0, from, frames, 2), 2, from, to, 1024);
            let expected = (frames as f64 * f64::from(to) / f64::from(from)).round() as usize;
            assert_eq!(out.len() / 2, expected, "{from} -> {to}");
        }
    }

    #[test]
    fn a_tone_is_preserved_with_low_distortion() {
        let (from, to) = (44_100, 48_000);
        let input = sine(1000.0, from, from as usize, 1);
        let out = resample_in_chunks(&input, 1, from, to, 333);
        let ideal = sine(1000.0, to, out.len(), 1);
        // Ignore the edges, where the filter sees the implicit silence.
        let (body, ideal_body) = (
            &out[1000..out.len() - 1000],
            &ideal[1000..ideal.len() - 1000],
        );
        let noise: f64 = body
            .iter()
            .zip(ideal_body)
            .map(|(a, b)| f64::from(a - b).powi(2))
            .sum();
        let signal: f64 = ideal_body.iter().map(|b| f64::from(*b).powi(2)).sum();
        let snr = 10.0 * (signal / noise).log10();
        assert!(snr > 70.0, "SNR {snr:.1} dB");
    }

    #[test]
    fn chunk_size_does_not_change_the_result() {
        let input = sine(3000.0, 44_100, 5000, 2);
        let a = resample_in_chunks(&input, 2, 44_100, 48_000, 7);
        let b = resample_in_chunks(&input, 2, 44_100, 48_000, 4096);
        assert_eq!(a, b);
    }

    #[test]
    fn content_above_the_new_nyquist_is_removed() {
        // 20 kHz cannot exist at 16 kHz: it must be filtered, not aliased to 4 kHz.
        let input = sine(20_000.0, 48_000, 48_000, 1);
        let out = resample_in_chunks(&input, 1, 48_000, 16_000, 1024);
        let rms = (out[500..out.len() - 500].iter().map(|v| v * v).sum::<f32>()
            / (out.len() - 1000) as f32)
            .sqrt();
        assert!(rms < 0.001, "aliased energy {rms}");
    }
}
