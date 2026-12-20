//! Lock-free audio output wrapper built on `cpal` and `ringbuf`.

use crate::error::AudioError;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
use ringbuf::traits::{Consumer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};

const RING_BUFFER_DURATION_MS: usize = 300;

/// Lists all available output audio device names on the host.
#[must_use]
pub fn list_output_devices() -> Vec<String> {
    let host = cpal::default_host();
    let Ok(devices) = host.output_devices() else {
        return Vec::new();
    };
    devices
        .filter_map(|dev| dev.description().ok().map(|d| d.name().to_string()))
        .collect()
}

/// Computes a perceptually scaled RMS energy level in `0.0..=1.0` from interleaved `f32` PCM.
#[must_use]
pub fn compute_pcm_rms_level(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sum_sq = 0.0_f32;
    let mut count = 0_usize;
    for &s in samples {
        if s.is_finite() {
            let clamped = s.clamp(-1.0, 1.0);
            sum_sq += clamped * clamped;
            count += 1;
        }
    }
    if count == 0 {
        return 0.0;
    }
    let rms = (sum_sq / count as f32).sqrt();
    // Gentle soft-knee curve so normal music tracks stay expressive without pinning at 1.0.
    (rms * 1.35).clamp(0.0, 1.0).sqrt().clamp(0.0, 1.0)
}

/// Atomic state shared between the engine, decoder thread, and real-time audio callback.
pub struct OutputMetrics {
    paused: AtomicBool,
    volume_bits: AtomicU32,
    audio_level_bits: AtomicU32,
    samples_consumed: AtomicU64,
    underruns: AtomicU64,
    sample_rate: AtomicU32,
    channels: AtomicU32,
    pause_gate: (Mutex<bool>, Condvar),
}

impl OutputMetrics {
    fn new(sample_rate: u32, channels: u16, initial_volume: f32) -> Self {
        Self {
            paused: AtomicBool::new(true),
            volume_bits: AtomicU32::new(initial_volume.clamp(0.0, 1.0).to_bits()),
            audio_level_bits: AtomicU32::new(0.0_f32.to_bits()),
            samples_consumed: AtomicU64::new(0),
            underruns: AtomicU64::new(0),
            sample_rate: AtomicU32::new(sample_rate.max(1)),
            channels: AtomicU32::new(u32::from(channels.max(1))),
            pause_gate: (Mutex::new(true), Condvar::new()),
        }
    }

    fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Release);
        if paused {
            self.audio_level_bits
                .store(0.0_f32.to_bits(), Ordering::Release);
        }
        if let Ok(mut guard) = self.pause_gate.0.lock() {
            *guard = paused;
            self.pause_gate.1.notify_all();
        }
    }

    #[cfg(test)]
    pub(crate) fn new_for_test(sample_rate: u32, channels: u16) -> Self {
        Self::new(sample_rate, channels, 1.0)
    }

    #[cfg(test)]
    pub(crate) fn set_paused_for_test(&self, paused: bool) {
        self.set_paused(paused);
    }

    /// Stores the latest lock-free PCM RMS audio energy level (`0.0..=1.0`).
    pub fn set_audio_level(&self, level: f32) {
        let clamped = if level.is_finite() {
            level.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.audio_level_bits
            .store(clamped.to_bits(), Ordering::Release);
    }

    /// Returns the latest lock-free PCM RMS audio energy level (`0.0..=1.0`).
    #[must_use]
    pub fn audio_level(&self) -> f32 {
        let v = f32::from_bits(self.audio_level_bits.load(Ordering::Acquire));
        if v.is_finite() {
            v.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// Returns `true` when audio output is currently paused.
    #[must_use]
    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }

    /// Wakes a decoder thread waiting on the pause gate (e.g. during cancel/stop).
    pub fn wake_decoder(&self) {
        if let Ok(_guard) = self.pause_gate.0.lock() {
            self.pause_gate.1.notify_all();
        }
    }

    /// Sleeps efficiently when output is paused and the ring buffer is full (`0%` CPU).
    pub fn wait_while_paused(&self, timeout: std::time::Duration) {
        if !self.paused.load(Ordering::Acquire) {
            return;
        }
        if let Ok(guard) = self.pause_gate.0.lock()
            && *guard
        {
            let _ = self.pause_gate.1.wait_timeout(guard, timeout);
        }
    }

    /// Sets playback volume clamped to `0.0..=1.0`.
    pub fn set_volume(&self, volume: f32) {
        let clamped = if volume.is_finite() {
            volume.clamp(0.0, 1.0)
        } else {
            1.0
        };
        self.volume_bits.store(clamped.to_bits(), Ordering::Release);
    }

    /// Returns the active output sample rate in Hz.
    #[must_use]
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate.load(Ordering::Acquire)
    }

    /// Returns the active output channel count.
    #[must_use]
    pub fn channels(&self) -> usize {
        self.channels.load(Ordering::Acquire) as usize
    }

    /// Returns cumulative interleaved samples consumed by the audio callback since last reset.
    #[must_use]
    pub fn samples_consumed(&self) -> u64 {
        self.samples_consumed.load(Ordering::Acquire)
    }

    /// Returns cumulative underrun events detected by the audio callback.
    #[must_use]
    pub fn underruns(&self) -> u64 {
        self.underruns.load(Ordering::Acquire)
    }
}

/// Thread-safe handle allowing the decoder thread to push PCM samples into the active ring buffer.
#[derive(Clone)]
pub struct AudioSink {
    producer: Arc<Mutex<HeapProd<f32>>>,
    metrics: Arc<OutputMetrics>,
}

impl AudioSink {
    /// Returns the active device sample rate in Hz.
    #[must_use]
    pub fn sample_rate(&self) -> u32 {
        self.metrics.sample_rate()
    }

    /// Returns the active device channel count.
    #[must_use]
    pub fn channels(&self) -> usize {
        self.metrics.channels()
    }

    /// Pushes as many interleaved `f32` samples as currently fit in the ring buffer and updates
    /// the lock-free RMS audio energy level on the producer side (zero work in the `cpal` callback).
    #[must_use]
    pub fn push_slice(&self, samples: &[f32]) -> usize {
        let pushed = match self.producer.lock() {
            Ok(mut prod) => prod.push_slice(samples),
            Err(_) => 0,
        };
        if pushed > 0 {
            let level = compute_pcm_rms_level(&samples[..pushed]);
            self.metrics.set_audio_level(level);
        }
        pushed
    }
}

enum OutputCmd {
    SetDevice(Option<String>, std::sync::mpsc::Sender<Result<(), AudioError>>),
    Pause,
    Resume,
    Flush(std::sync::mpsc::Sender<()>),
    Shutdown,
}

/// Owns the `cpal::Stream` on a dedicated non-async thread so platform `!Send` streams stay safe.
pub struct OutputHandle {
    tx: std::sync::mpsc::Sender<OutputCmd>,
    sink: AudioSink,
    metrics: Arc<OutputMetrics>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl OutputHandle {
    /// Opens the requested output device (falling back to the default device) and starts the
    /// paused output controller thread.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::Device`] if no output device is available or stream creation fails.
    pub fn open(device_name: Option<String>, initial_volume: f32) -> Result<Self, AudioError> {
        let (init_tx, init_rx) = std::sync::mpsc::channel();
        let (tx, rx) = std::sync::mpsc::channel::<OutputCmd>();

        let worker = std::thread::Builder::new()
            .name("sc-audio-output".to_string())
            .spawn(move || {
                run_output_thread(device_name, initial_volume, init_tx, rx);
            })
            .map_err(|e| AudioError::Device(format!("failed to spawn audio output thread: {e}")))?;

        let (sink, metrics) = init_rx
            .recv()
            .map_err(|_| AudioError::Device("audio output thread exited during init".to_string()))??;

        Ok(Self {
            tx,
            sink,
            metrics,
            worker: Some(worker),
        })
    }

    /// Returns a cloneable [`AudioSink`] for the decoder thread.
    #[must_use]
    pub fn sink(&self) -> AudioSink {
        self.sink.clone()
    }

    /// Returns shared atomic output metrics.
    #[must_use]
    pub fn metrics(&self) -> Arc<OutputMetrics> {
        Arc::clone(&self.metrics)
    }

    /// Updates output volume clamped to `0.0..=1.0`.
    pub fn set_volume(&self, volume: f32) {
        self.metrics.set_volume(volume);
    }

    /// Pauses hardware output (`0%` CPU while paused).
    pub fn pause(&self) {
        self.metrics.set_paused(true);
        let _ = self.tx.send(OutputCmd::Pause);
    }

    /// Resumes hardware output.
    pub fn resume(&self) {
        self.metrics.set_paused(false);
        let _ = self.tx.send(OutputCmd::Resume);
    }

    /// Discards queued PCM samples after stopping the decoder thread (used on seek/track switch).
    pub fn flush(&self) {
        let (ack_tx, ack_rx) = std::sync::mpsc::channel();
        if self.tx.send(OutputCmd::Flush(ack_tx)).is_ok() {
            let _ = ack_rx.recv_timeout(std::time::Duration::from_millis(250));
        }
    }

    /// Reopens the output stream on a named device (or system default when `None`).
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::Device`] if the device could not be opened.
    pub fn set_device(&self, name: Option<String>) -> Result<(), AudioError> {
        let (ack_tx, ack_rx) = std::sync::mpsc::channel();
        self.tx
            .send(OutputCmd::SetDevice(name, ack_tx))
            .map_err(|_| AudioError::Device("audio output thread unavailable".to_string()))?;
        ack_rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .map_err(|_| AudioError::Device("timed out switching audio output device".to_string()))?
    }
}

impl Drop for OutputHandle {
    fn drop(&mut self) {
        self.metrics.set_paused(true);
        let _ = self.tx.send(OutputCmd::Shutdown);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

struct ActiveStream {
    stream: Stream,
    consumer: Arc<Mutex<HeapCons<f32>>>,
    producer: Arc<Mutex<HeapProd<f32>>>,
    is_running: bool,
}

fn run_output_thread(
    initial_device: Option<String>,
    initial_volume: f32,
    init_tx: std::sync::mpsc::Sender<Result<(AudioSink, Arc<OutputMetrics>), AudioError>>,
    rx: std::sync::mpsc::Receiver<OutputCmd>,
) {
    let metrics = Arc::new(OutputMetrics::new(48_000, 2, initial_volume));
    let mut active = match build_active_stream(initial_device.as_deref(), &metrics) {
        Ok(s) => s,
        Err(e) => {
            let _ = init_tx.send(Err(e));
            return;
        }
    };

    let sink = AudioSink {
        producer: Arc::clone(&active.producer),
        metrics: Arc::clone(&metrics),
    };
    if init_tx.send(Ok((sink, Arc::clone(&metrics)))).is_err() {
        return;
    }

    while let Ok(cmd) = rx.recv() {
        match cmd {
            OutputCmd::Pause => {
                if active.is_running {
                    let _ = active.stream.pause();
                    active.is_running = false;
                }
            }
            OutputCmd::Resume => {
                if !active.is_running {
                    if let Err(e) = active.stream.play() {
                        tracing::warn!(error = %e, "failed to resume audio output stream");
                    } else {
                        active.is_running = true;
                    }
                }
            }
            OutputCmd::Flush(ack) => {
                if let Ok(mut cons) = active.consumer.lock() {
                    cons.clear();
                }
                metrics.samples_consumed.store(0, Ordering::Release);
                metrics.set_audio_level(0.0);
                let _ = ack.send(());
            }
            OutputCmd::SetDevice(name, ack) => {
                let was_running = active.is_running;
                let shared_prod = Arc::clone(&active.producer);
                match build_active_stream_with_shared(name.as_deref(), &metrics, shared_prod) {
                    Ok(mut next) => {
                        if was_running && next.stream.play().is_ok() {
                            next.is_running = true;
                        }
                        active = next;
                        let _ = ack.send(Ok(()));
                    }
                    Err(e) => {
                        let _ = ack.send(Err(e));
                    }
                }
            }
            OutputCmd::Shutdown => {
                let _ = active.stream.pause();
                break;
            }
        }
    }
}

fn select_device(name: Option<&str>) -> Result<cpal::Device, AudioError> {
    let host = cpal::default_host();
    if let Some(target) = name.map(str::trim).filter(|s| !s.is_empty())
        && let Ok(devices) = host.output_devices()
    {
        for dev in devices {
            if dev
                .description()
                .ok()
                .is_some_and(|d| d.name().eq_ignore_ascii_case(target))
            {
                return Ok(dev);
            }
        }
        tracing::warn!(device = target, "requested audio device not found, using default");
    }
    host.default_output_device()
        .ok_or_else(|| AudioError::Device("no default audio output device available".to_string()))
}

fn build_active_stream(
    device_name: Option<&str>,
    metrics: &Arc<OutputMetrics>,
) -> Result<ActiveStream, AudioError> {
    let device = select_device(device_name)?;
    let supported = device
        .default_output_config()
        .map_err(|e| AudioError::Device(format!("failed to query default output config: {e}")))?;

    let sample_format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let rb_len = ((config.sample_rate as usize)
        .saturating_mul(config.channels as usize)
        .saturating_mul(RING_BUFFER_DURATION_MS)
        / 1000)
        .max(4096);

    let (prod, cons) = HeapRb::<f32>::new(rb_len).split();
    let prod_arc = Arc::new(Mutex::new(prod));
    let cons_arc = Arc::new(Mutex::new(cons));

    metrics.sample_rate.store(config.sample_rate, Ordering::Release);
    metrics
        .channels
        .store(u32::from(config.channels), Ordering::Release);
    metrics.samples_consumed.store(0, Ordering::Release);

    let stream = build_typed_stream(&device, &config, sample_format, &cons_arc, metrics)?;
    let _ = stream.pause();

    Ok(ActiveStream {
        stream,
        consumer: cons_arc,
        producer: prod_arc,
        is_running: false,
    })
}

fn build_active_stream_with_shared(
    device_name: Option<&str>,
    metrics: &Arc<OutputMetrics>,
    shared_producer: Arc<Mutex<HeapProd<f32>>>,
) -> Result<ActiveStream, AudioError> {
    let device = select_device(device_name)?;
    let supported = device
        .default_output_config()
        .map_err(|e| AudioError::Device(format!("failed to query default output config: {e}")))?;

    let sample_format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let rb_len = ((config.sample_rate as usize)
        .saturating_mul(config.channels as usize)
        .saturating_mul(RING_BUFFER_DURATION_MS)
        / 1000)
        .max(4096);

    let (prod, cons) = HeapRb::<f32>::new(rb_len).split();
    let cons_arc = Arc::new(Mutex::new(cons));
    // Build the OS output stream before replacing the shared producer so a device error
    // leaves the previously active stream and ring buffer intact.
    let stream = build_typed_stream(&device, &config, sample_format, &cons_arc, metrics)?;
    let _ = stream.pause();

    if let Ok(mut guard) = shared_producer.lock() {
        *guard = prod;
    } else {
        return Err(AudioError::Device("audio producer lock poisoned".to_string()));
    }

    metrics.sample_rate.store(config.sample_rate, Ordering::Release);
    metrics
        .channels
        .store(u32::from(config.channels), Ordering::Release);
    metrics.samples_consumed.store(0, Ordering::Release);

    Ok(ActiveStream {
        stream,
        consumer: cons_arc,
        producer: shared_producer,
        is_running: false,
    })
}

fn build_typed_stream(
    device: &cpal::Device,
    config: &StreamConfig,
    sample_format: SampleFormat,
    consumer: &Arc<Mutex<HeapCons<f32>>>,
    metrics: &Arc<OutputMetrics>,
) -> Result<Stream, AudioError> {
    let err_fn = |err| {
        tracing::warn!(error = %err, "cpal output stream error");
    };
    let cons_cb = Arc::clone(consumer);
    let metrics_cb = Arc::clone(metrics);

    let stream = match sample_format {
        SampleFormat::F32 => device.build_output_stream(
            *config,
            move |data: &mut [f32], _| write_output::<f32>(data, &cons_cb, &metrics_cb),
            err_fn,
            None,
        ),
        SampleFormat::I16 => device.build_output_stream(
            *config,
            move |data: &mut [i16], _| write_output::<i16>(data, &cons_cb, &metrics_cb),
            err_fn,
            None,
        ),
        SampleFormat::U16 => device.build_output_stream(
            *config,
            move |data: &mut [u16], _| write_output::<u16>(data, &cons_cb, &metrics_cb),
            err_fn,
            None,
        ),
        SampleFormat::I32 => device.build_output_stream(
            *config,
            move |data: &mut [i32], _| write_output::<i32>(data, &cons_cb, &metrics_cb),
            err_fn,
            None,
        ),
        other => {
            return Err(AudioError::Device(format!(
                "unsupported output sample format {other:?}"
            )));
        }
    };

    stream.map_err(|e| AudioError::Device(format!("failed to build output stream: {e}")))
}

/// Real-time safe callback: zero allocations, zero blocking, zero logging.
fn write_output<T>(
    output: &mut [T],
    consumer: &Mutex<HeapCons<f32>>,
    metrics: &OutputMetrics,
) where
    T: SizedSample + FromSample<f32>,
{
    if metrics.paused.load(Ordering::Acquire) {
        output.fill(T::EQUILIBRIUM);
        return;
    }

    let volume = f32::from_bits(metrics.volume_bits.load(Ordering::Acquire));
    let Ok(mut cons) = consumer.try_lock() else {
        // Flush in progress on control thread; output silence for this single buffer.
        output.fill(T::EQUILIBRIUM);
        return;
    };

    let mut read_count: u64 = 0;
    let mut underrun = false;
    for slot in output.iter_mut() {
        match cons.try_pop() {
            Some(sample) => {
                *slot = T::from_sample((sample * volume).clamp(-1.0, 1.0));
                read_count += 1;
            }
            None => {
                *slot = T::EQUILIBRIUM;
                underrun = true;
            }
        }
    }

    if read_count > 0 {
        metrics
            .samples_consumed
            .fetch_add(read_count, Ordering::Relaxed);
    }
    if underrun {
        metrics.underruns.fetch_add(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_pcm_rms_level_is_bounded_and_finite() {
        assert_eq!(compute_pcm_rms_level(&[]), 0.0);
        assert_eq!(compute_pcm_rms_level(&[0.0, 0.0, 0.0]), 0.0);
        assert_eq!(compute_pcm_rms_level(&[f32::NAN, f32::INFINITY, f32::NEG_INFINITY]), 0.0);

        let loud = compute_pcm_rms_level(&[1.0, -1.0, 1.0, -1.0]);
        assert!((0.0..=1.0).contains(&loud));
        assert!(loud > 0.9);

        let mid = compute_pcm_rms_level(&[0.25, -0.25, 0.25, -0.25]);
        let quiet = compute_pcm_rms_level(&[0.05, -0.05, 0.05, -0.05]);
        assert!(quiet > 0.0 && quiet < mid && mid < loud);
    }

    #[test]
    fn output_metrics_resets_audio_level_on_pause() {
        let metrics = OutputMetrics::new(48_000, 2, 0.8);
        metrics.set_paused(false);
        metrics.set_audio_level(0.75);
        assert!((metrics.audio_level() - 0.75).abs() < 1e-4);

        metrics.set_audio_level(f32::NAN);
        assert_eq!(metrics.audio_level(), 0.0);

        metrics.set_audio_level(2.5);
        assert_eq!(metrics.audio_level(), 1.0);

        metrics.set_paused(true);
        assert_eq!(metrics.audio_level(), 0.0);
    }
}
