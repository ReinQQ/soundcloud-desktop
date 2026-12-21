//! Real-time safe, lock-free, allocation-free audio DSP pipeline:
//! - 5-band biquad EQ (`60 Hz`, `230 Hz`, `910 Hz`, `3.6 kHz`, `14 kHz`, `-12..=+12 dB`).
//! - Smooth automatic volume normalization with soft-knee peak limiting.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

/// Center frequencies (Hz) for the 5-band equalizer.
pub const EQ_BAND_FREQS_HZ: [f32; 5] = [60.0, 230.0, 910.0, 3_600.0, 14_000.0];
/// Concise human-readable band labels for UI display.
pub const EQ_BAND_LABELS: [&str; 5] = ["60 Hz", "230 Hz", "910 Hz", "3.6 kHz", "14 kHz"];
/// Minimum EQ band gain in decibels.
pub const EQ_MIN_DB: f32 = -12.0;
/// Maximum EQ band gain in decibels.
pub const EQ_MAX_DB: f32 = 12.0;

const MAX_DSP_CHANNELS: usize = 8;
const DENORMAL_FLOOR: f32 = 1e-20;

/// Lock-free atomic parameter snapshot shared between UI/engine and the real-time `cpal` callback.
pub struct AtomicDspParams {
    eq_enabled: AtomicBool,
    eq_bands_bits: [AtomicU32; 5],
    norm_enabled: AtomicBool,
    generation: AtomicU64,
    reset_seq: AtomicU64,
}

impl Default for AtomicDspParams {
    fn default() -> Self {
        Self::new(false, [0.0; 5], false)
    }
}

impl AtomicDspParams {
    /// Creates a new lock-free DSP parameter container with initial EQ and normalization settings.
    #[must_use]
    pub fn new(eq_enabled: bool, bands_db: [f32; 5], norm_enabled: bool) -> Self {
        let clamped = clamp_bands(bands_db);
        Self {
            eq_enabled: AtomicBool::new(eq_enabled),
            eq_bands_bits: std::array::from_fn(|i| AtomicU32::new(clamped[i].to_bits())),
            norm_enabled: AtomicBool::new(norm_enabled),
            generation: AtomicU64::new(1),
            reset_seq: AtomicU64::new(0),
        }
    }

    /// Updates EQ bypass and 5-band gains atomically without interrupting playback.
    pub fn set_eq(&self, enabled: bool, bands_db: [f32; 5]) {
        let clamped = clamp_bands(bands_db);
        for (slot, val) in self.eq_bands_bits.iter().zip(clamped.iter()) {
            slot.store(val.to_bits(), Ordering::Relaxed);
        }
        self.eq_enabled.store(enabled, Ordering::Relaxed);
        self.generation.fetch_add(1, Ordering::Release);
    }

    /// Updates volume normalization toggle atomically without interrupting playback.
    pub fn set_normalization(&self, enabled: bool) {
        self.norm_enabled.store(enabled, Ordering::Relaxed);
        self.generation.fetch_add(1, Ordering::Release);
    }

    /// Signals the audio callback to clear filter delay lines and normalizer envelope (on flush/seek).
    pub fn request_reset(&self) {
        self.reset_seq.fetch_add(1, Ordering::Release);
    }

    fn load_generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    fn load_reset_seq(&self) -> u64 {
        self.reset_seq.load(Ordering::Acquire)
    }

    fn load_snapshot(&self) -> (bool, [f32; 5], bool) {
        let eq_enabled = self.eq_enabled.load(Ordering::Relaxed);
        let norm_enabled = self.norm_enabled.load(Ordering::Relaxed);
        let bands = std::array::from_fn(|i| {
            let v = f32::from_bits(self.eq_bands_bits[i].load(Ordering::Relaxed));
            if v.is_finite() {
                v.clamp(EQ_MIN_DB, EQ_MAX_DB)
            } else {
                0.0
            }
        });
        (eq_enabled, bands, norm_enabled)
    }
}

fn clamp_bands(bands_db: [f32; 5]) -> [f32; 5] {
    std::array::from_fn(|i| {
        let v = bands_db[i];
        if v.is_finite() {
            v.clamp(EQ_MIN_DB, EQ_MAX_DB)
        } else {
            0.0
        }
    })
}

/// Normalized biquad filter coefficients (Direct Form II Transposed).
#[derive(Debug, Clone, Copy)]
struct BiquadCoeffs {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    is_bypass: bool,
}

impl BiquadCoeffs {
    const UNITY: Self = Self {
        b0: 1.0,
        b1: 0.0,
        b2: 0.0,
        a1: 0.0,
        a2: 0.0,
        is_bypass: true,
    };

    fn low_shelf(freq_hz: f32, sample_rate: f32, gain_db: f32) -> Self {
        if gain_db.abs() < 0.05 || sample_rate < 1_000.0 {
            return Self::UNITY;
        }
        let f = freq_hz.clamp(20.0, sample_rate * 0.44);
        let a = 10.0_f32.powf(gain_db / 40.0);
        let w0 = std::f32::consts::TAU * f / sample_rate;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / std::f32::consts::SQRT_2;
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

        let b0 = a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha);
        let b1 = 2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0);
        let b2 = a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha);
        let a0 = (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
        let a1 = -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0);
        let a2 = (a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha;
        Self::normalize(b0, b1, b2, a0, a1, a2)
    }

    fn high_shelf(freq_hz: f32, sample_rate: f32, gain_db: f32) -> Self {
        if gain_db.abs() < 0.05 || sample_rate < 1_000.0 {
            return Self::UNITY;
        }
        let f = freq_hz.clamp(20.0, sample_rate * 0.44);
        let a = 10.0_f32.powf(gain_db / 40.0);
        let w0 = std::f32::consts::TAU * f / sample_rate;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / std::f32::consts::SQRT_2;
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

        let b0 = a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha);
        let b1 = -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0);
        let b2 = a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha);
        let a0 = (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
        let a1 = 2.0 * ((a - 1.0) - (a + 1.0) * cos_w0);
        let a2 = (a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha;
        Self::normalize(b0, b1, b2, a0, a1, a2)
    }

    fn peaking(freq_hz: f32, sample_rate: f32, q: f32, gain_db: f32) -> Self {
        if gain_db.abs() < 0.05 || sample_rate < 1_000.0 {
            return Self::UNITY;
        }
        let f = freq_hz.clamp(20.0, sample_rate * 0.44);
        let a = 10.0_f32.powf(gain_db / 40.0);
        let w0 = std::f32::consts::TAU * f / sample_rate;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / (2.0 * q.max(0.2));

        let b0 = 1.0 + alpha * a;
        let b1 = -2.0 * cos_w0;
        let b2 = 1.0 - alpha * a;
        let a0 = 1.0 + alpha / a;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha / a;
        Self::normalize(b0, b1, b2, a0, a1, a2)
    }

    fn normalize(b0: f32, b1: f32, b2: f32, a0: f32, a1: f32, a2: f32) -> Self {
        if !a0.is_finite() || a0.abs() < 1e-8 {
            return Self::UNITY;
        }
        let inv_a0 = 1.0 / a0;
        let c = Self {
            b0: b0 * inv_a0,
            b1: b1 * inv_a0,
            b2: b2 * inv_a0,
            a1: a1 * inv_a0,
            a2: a2 * inv_a0,
            is_bypass: false,
        };
        if c.b0.is_finite()
            && c.b1.is_finite()
            && c.b2.is_finite()
            && c.a1.is_finite()
            && c.a2.is_finite()
        {
            c
        } else {
            Self::UNITY
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct BiquadState {
    z1: f32,
    z2: f32,
}

impl BiquadState {
    #[inline]
    fn process(&mut self, x: f32, c: &BiquadCoeffs) -> f32 {
        if c.is_bypass {
            return x;
        }
        let y = c.b0 * x + self.z1;
        let next_z1 = c.b1 * x - c.a1 * y + self.z2;
        let next_z2 = c.b2 * x - c.a2 * y;
        self.z1 = if next_z1.abs() < DENORMAL_FLOOR || !next_z1.is_finite() {
            0.0
        } else {
            next_z1
        };
        self.z2 = if next_z2.abs() < DENORMAL_FLOOR || !next_z2.is_finite() {
            0.0
        } else {
            next_z2
        };
        if y.is_finite() {
            y
        } else {
            0.0
        }
    }
}

/// Smooth soft-knee peak limiter keeping processed output cleanly below `0 dBFS`.
#[inline]
#[must_use]
pub fn soft_limit(sample: f32) -> f32 {
    if !sample.is_finite() {
        return 0.0;
    }
    const KNEE: f32 = 0.86;
    const CEIL: f32 = 0.99;
    let abs = sample.abs();
    if abs <= KNEE {
        return sample;
    }
    let excess = (abs - KNEE) / (CEIL - KNEE);
    let limited = KNEE + (CEIL - KNEE) * excess.tanh();
    sample.signum() * limited.min(CEIL)
}

/// Real-time safe DSP processor owned exclusively by the `cpal` audio callback thread.
///
/// Zero heap allocations, zero locks, and fixed stack footprint.
pub struct AudioDspProcessor {
    sample_rate: f32,
    eq_enabled: bool,
    norm_enabled: bool,
    applied_gen: u64,
    applied_reset_seq: u64,
    coeffs: [BiquadCoeffs; 5],
    states: [[BiquadState; 5]; MAX_DSP_CHANNELS],
    rms_sq: f32,
    norm_gain: f32,
    env_attack: f32,
    env_release: f32,
    gain_slew: f32,
}

impl AudioDspProcessor {
    /// Creates a new fixed-size DSP processor tuned to `sample_rate`.
    #[must_use]
    pub fn new(sample_rate: u32) -> Self {
        let sr = (sample_rate.max(8_000)) as f32;
        Self {
            sample_rate: sr,
            eq_enabled: false,
            norm_enabled: false,
            applied_gen: 0,
            applied_reset_seq: 0,
            coeffs: [BiquadCoeffs::UNITY; 5],
            states: [[BiquadState::default(); 5]; MAX_DSP_CHANNELS],
            rms_sq: 0.04,
            norm_gain: 1.0,
            env_attack: 1.0 - (-1.0 / (sr * 0.08)).exp(),
            env_release: 1.0 - (-1.0 / (sr * 0.65)).exp(),
            gain_slew: 1.0 - (-1.0 / (sr * 0.18)).exp(),
        }
    }

    /// Synchronizes lock-free atomic parameters and reset requests once per `cpal` audio buffer.
    pub fn sync(&mut self, params: &AtomicDspParams) {
        let reset_seq = params.load_reset_seq();
        if reset_seq != self.applied_reset_seq {
            self.applied_reset_seq = reset_seq;
            self.reset_state();
        }
        let dsp_gen = params.load_generation();
        if dsp_gen != self.applied_gen {
            self.applied_gen = dsp_gen;
            let (eq_enabled, bands_db, norm_enabled) = params.load_snapshot();
            self.apply_settings(eq_enabled, bands_db, norm_enabled);
        }
    }

    /// Applies EQ and normalization parameters directly (also used in deterministic unit tests).
    pub fn apply_settings(&mut self, eq_enabled: bool, bands_db: [f32; 5], norm_enabled: bool) {
        let was_eq = self.eq_enabled;
        self.eq_enabled = eq_enabled;
        self.norm_enabled = norm_enabled;
        if eq_enabled {
            let sr = self.sample_rate;
            self.coeffs = [
                BiquadCoeffs::low_shelf(EQ_BAND_FREQS_HZ[0], sr, bands_db[0]),
                BiquadCoeffs::peaking(EQ_BAND_FREQS_HZ[1], sr, 1.15, bands_db[1]),
                BiquadCoeffs::peaking(EQ_BAND_FREQS_HZ[2], sr, 1.15, bands_db[2]),
                BiquadCoeffs::peaking(EQ_BAND_FREQS_HZ[3], sr, 1.15, bands_db[3]),
                BiquadCoeffs::high_shelf(EQ_BAND_FREQS_HZ[4], sr, bands_db[4]),
            ];
            if !was_eq {
                self.states = [[BiquadState::default(); 5]; MAX_DSP_CHANNELS];
            }
        } else {
            self.coeffs = [BiquadCoeffs::UNITY; 5];
        }
    }

    /// Clears all biquad delay lines and resets automatic gain leveling back to unity.
    pub fn reset_state(&mut self) {
        self.states = [[BiquadState::default(); 5]; MAX_DSP_CHANNELS];
        self.rms_sq = 0.04;
        self.norm_gain = 1.0;
    }

    /// Processes a single sample for channel `ch`, returning post-EQ / post-normalization audio.
    #[inline]
    pub fn process_sample(&mut self, ch: usize, raw: f32) -> f32 {
        let mut x = if raw.is_finite() { raw } else { 0.0 };

        if self.eq_enabled {
            let ch_idx = ch.min(MAX_DSP_CHANNELS - 1);
            let ch_state = &mut self.states[ch_idx];
            for band in 0..5 {
                x = ch_state[band].process(x, &self.coeffs[band]);
            }
        }

        if self.norm_enabled {
            // Update shared RMS envelope on channel 0 (or mono) so stereo image never shifts.
            if ch == 0 {
                let sq = (x * x).min(4.0);
                let coeff = if sq > self.rms_sq {
                    self.env_attack
                } else {
                    self.env_release
                };
                self.rms_sq += (sq - self.rms_sq) * coeff;
                if self.rms_sq < DENORMAL_FLOOR || !self.rms_sq.is_finite() {
                    self.rms_sq = 0.0;
                }
                let rms = self.rms_sq.sqrt();
                // Target ~-14 dBFS RMS (0.20 linear) with gentle gain bounds (-7 dB .. +7 dB).
                // Keep quiet silence near unity to avoid boosting noise floor.
                let target_gain = if rms > 0.008 {
                    (0.20 / rms).clamp(0.45, 2.25)
                } else {
                    1.0
                };
                self.norm_gain += (target_gain - self.norm_gain) * self.gain_slew;
            }
            x = soft_limit(x * self.norm_gain);
        } else if self.eq_enabled {
            // Protect speakers when boosting EQ bands by up to +12 dB.
            x = soft_limit(x);
        }

        x
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measure_rms(samples: &[f32]) -> f32 {
        let sum: f32 = samples.iter().map(|&s| s * s).sum();
        (sum / samples.len().max(1) as f32).sqrt()
    }

    #[test]
    fn biquad_flat_eq_is_unity_and_stable() {
        let mut dsp = AudioDspProcessor::new(48_000);
        dsp.apply_settings(true, [0.0; 5], false);
        for i in 0..2048 {
            let s = (std::f32::consts::TAU * 440.0 * i as f32 / 48_000.0).sin() * 0.5;
            let y = dsp.process_sample(0, s);
            assert!((y - s).abs() < 1e-5);
        }
    }

    #[test]
    fn biquad_bass_boost_amplifies_low_freq_without_instability() {
        let sr = 48_000_u32;
        let mut dsp = AudioDspProcessor::new(sr);
        dsp.apply_settings(true, [9.0, 0.0, 0.0, 0.0, 0.0], false);

        let mut low_in = Vec::with_capacity(4096);
        let mut low_out = Vec::with_capacity(4096);
        for i in 0..4096 {
            let s = (std::f32::consts::TAU * 60.0 * i as f32 / sr as f32).sin() * 0.2;
            low_in.push(s);
            let y = dsp.process_sample(0, s);
            assert!(y.is_finite() && y.abs() <= 1.0);
            low_out.push(y);
        }
        let rms_in = measure_rms(&low_in[1024..]);
        let rms_out = measure_rms(&low_out[1024..]);
        // At corner frequency 60 Hz, a +9 dB low-shelf reaches +4.5 dB (~1.68x amplitude).
        assert!(rms_out > rms_in * 1.55);

        // Well below corner (25 Hz), the +9 dB low-shelf approaches full +9 dB (~2.6x).
        dsp.reset_state();
        let mut sub_in = Vec::with_capacity(8192);
        let mut sub_out = Vec::with_capacity(8192);
        for i in 0..8192 {
            let s = (std::f32::consts::TAU * 25.0 * i as f32 / sr as f32).sin() * 0.15;
            sub_in.push(s);
            sub_out.push(dsp.process_sample(0, s));
        }
        assert!(measure_rms(&sub_out[2048..]) > measure_rms(&sub_in[2048..]) * 2.2);

        // Verify extreme +12 dB across all bands stays bounded by soft_limit.
        dsp.reset_state();
        dsp.apply_settings(true, [12.0; 5], false);
        for i in 0..2048 {
            let s = (std::f32::consts::TAU * 1_000.0 * i as f32 / sr as f32).sin() * 0.9;
            let y = dsp.process_sample(0, s);
            assert!(y.is_finite() && y.abs() <= 0.991);
        }
    }

    #[test]
    fn volume_normalizer_lifts_quiet_tames_loud_and_prevents_clipping() {
        let sr = 48_000_u32;

        // Quiet track (~0.035 RMS) gets gently lifted once the 0.65s release envelope settles.
        let mut dsp_quiet = AudioDspProcessor::new(sr);
        dsp_quiet.apply_settings(false, [0.0; 5], true);
        let mut quiet_out = Vec::new();
        for i in 0..(sr as usize * 3) {
            let s = (std::f32::consts::TAU * 440.0 * i as f32 / sr as f32).sin() * 0.05;
            let y = dsp_quiet.process_sample(0, s);
            assert!(y.is_finite() && y.abs() <= 0.991);
            if i >= sr as usize * 2 {
                quiet_out.push(y);
            }
        }
        assert!(measure_rms(&quiet_out) > 0.065);

        // Loud track (~0.70 RMS) gets gently attenuated without clipping.
        let mut dsp_loud = AudioDspProcessor::new(sr);
        dsp_loud.apply_settings(false, [0.0; 5], true);
        let mut loud_out = Vec::new();
        for i in 0..(sr as usize * 2) {
            let s = (std::f32::consts::TAU * 440.0 * i as f32 / sr as f32).sin() * 0.98;
            let y = dsp_loud.process_sample(0, s);
            assert!(y.is_finite() && y.abs() <= 0.991);
            if i >= sr as usize {
                loud_out.push(y);
            }
        }
        assert!(measure_rms(&loud_out) < 0.55);
    }
}
