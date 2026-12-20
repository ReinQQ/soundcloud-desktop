//! Lightweight linear resampler and channel mapper for converting decoded PCM frames
//! to the active audio output device format.

/// Stateful interleaved `f32` resampler and channel mapper.
pub struct PcmResampler {
    src_rate: u32,
    dst_rate: u32,
    src_channels: usize,
    dst_channels: usize,
    phase: f64,
    prev_frame: Vec<f32>,
    has_prev: bool,
    mapped_buf: Vec<f32>,
}

impl PcmResampler {
    /// Creates a new resampler converting from `(src_rate, src_channels)` to `(dst_rate, dst_channels)`.
    #[must_use]
    pub fn new(src_rate: u32, src_channels: usize, dst_rate: u32, dst_channels: usize) -> Self {
        let src_ch = src_channels.max(1);
        let dst_ch = dst_channels.max(1);
        Self {
            src_rate: src_rate.max(1),
            dst_rate: dst_rate.max(1),
            src_channels: src_ch,
            dst_channels: dst_ch,
            phase: 0.0,
            prev_frame: vec![0.0; dst_ch],
            has_prev: false,
            mapped_buf: Vec::new(),
        }
    }

    /// Reconfigures the resampler if the input stream format changes mid-track.
    pub fn ensure_format(&mut self, src_rate: u32, src_channels: usize) {
        let src_r = src_rate.max(1);
        let src_ch = src_channels.max(1);
        if self.src_rate != src_r || self.src_channels != src_ch {
            self.src_rate = src_r;
            self.src_channels = src_ch;
            self.phase = 0.0;
            self.has_prev = false;
            self.prev_frame.fill(0.0);
        }
    }

    /// Resets interpolation state after a seek or track change.
    pub fn reset(&mut self) {
        self.phase = 0.0;
        self.has_prev = false;
        self.prev_frame.fill(0.0);
    }

    /// Converts interleaved `input` samples into `output`, replacing `output`'s contents.
    pub fn process(&mut self, input: &[f32], output: &mut Vec<f32>) {
        output.clear();
        let src_frames = input.len() / self.src_channels;
        if src_frames == 0 {
            return;
        }

        if self.src_rate == self.dst_rate && self.src_channels == self.dst_channels {
            output.extend_from_slice(&input[..src_frames * self.src_channels]);
            return;
        }

        self.mapped_buf.clear();
        self.mapped_buf.reserve(src_frames * self.dst_channels);
        for frame in input.chunks_exact(self.src_channels).take(src_frames) {
            map_channels(frame, self.dst_channels, &mut self.mapped_buf);
        }

        if self.src_rate == self.dst_rate {
            output.extend_from_slice(&self.mapped_buf);
            return;
        }

        let step = f64::from(self.src_rate) / f64::from(self.dst_rate);
        let dst_ch = self.dst_channels;
        let est_frames = ((src_frames as f64 / step).ceil() as usize).saturating_add(2);
        output.reserve(est_frames * dst_ch);

        if !self.has_prev {
            self.prev_frame.copy_from_slice(&self.mapped_buf[..dst_ch]);
            self.has_prev = true;
        }

        while self.phase < src_frames as f64 {
            let idx = self.phase.floor() as isize;
            let frac = (self.phase - idx as f64) as f32;
            let next_idx = idx + 1;

            for ch in 0..dst_ch {
                let s0 = if idx < 0 {
                    self.prev_frame[ch]
                } else {
                    self.mapped_buf[(idx as usize) * dst_ch + ch]
                };
                let s1 = if next_idx <= 0 {
                    self.prev_frame[ch]
                } else if (next_idx as usize) < src_frames {
                    self.mapped_buf[(next_idx as usize) * dst_ch + ch]
                } else {
                    self.mapped_buf[(src_frames - 1) * dst_ch + ch]
                };
                output.push(s0 + (s1 - s0) * frac);
            }
            self.phase += step;
        }

        self.phase -= src_frames as f64;
        let last_start = (src_frames - 1) * dst_ch;
        self.prev_frame
            .copy_from_slice(&self.mapped_buf[last_start..last_start + dst_ch]);
    }
}

fn map_channels(src: &[f32], dst_channels: usize, out: &mut Vec<f32>) {
    match (src.len(), dst_channels) {
        (1, n) => {
            let sample = src[0];
            for ch in 0..n {
                out.push(if ch < 2 { sample } else { 0.0 });
            }
        }
        (s, 1) if s >= 2 => {
            out.push((src[0] + src[1]) * 0.5);
        }
        (s, d) if s == d => {
            out.extend_from_slice(src);
        }
        (_s, d) => {
            for ch in 0..d {
                out.push(src.get(ch).copied().unwrap_or(0.0));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passthrough_preserves_samples_identically() {
        let mut r = PcmResampler::new(48_000, 2, 48_000, 2);
        let input = [0.25, -0.25, 0.5, -0.5];
        let mut out = Vec::new();
        r.process(&input, &mut out);
        assert_eq!(out, input);
    }

    #[test]
    fn mono_to_stereo_and_rate_conversion_match_expected_length() {
        let mut r = PcmResampler::new(44_100, 1, 48_000, 2);
        let input = vec![0.5_f32; 441];
        let mut out = Vec::new();
        r.process(&input, &mut out);
        let out_frames = out.len() / 2;
        assert!((478..=482).contains(&out_frames));
        assert!(out.iter().all(|s| (*s - 0.5).abs() < 1e-4));
    }
}
