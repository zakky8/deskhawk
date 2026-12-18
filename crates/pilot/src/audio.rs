//! Sound in and out.
//!
//! The parts with no device in them are always built and tested: the
//! resampler, the half-duplex gate, and the playback queue that is emptied
//! at once on an interruption. The device code (microphone and speaker
//! through `cpal`) sits behind the `audio` feature and is never opened by a
//! test that runs by default. Text mode opens no device at all.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long the microphone stays shut after the model's last sound, so the
/// tail of the speaker is not heard as the person.
pub const GATE_HOLD_MS: u64 = 200;

/// Where the model's voice goes.
pub trait AudioSink: Send + Sync {
    /// Queue speech for playback. `hz` is its sample rate.
    fn play(&self, pcm: &[i16], hz: u32);

    /// Drop everything not yet played. Returns how many milliseconds of the
    /// current reply were played.
    fn flush(&self) -> u64;

    /// The reply is complete; the next `play` starts a new one.
    fn reply_done(&self) {}
}

/// A sink that plays nothing. Used in text mode.
#[derive(Debug, Default)]
pub struct NullSink;

impl AudioSink for NullSink {
    fn play(&self, _pcm: &[i16], _hz: u32) {}

    fn flush(&self) -> u64 {
        0
    }
}

/// Mix interleaved channels down to one.
pub fn downmix(interleaved: &[i16], channels: usize) -> Vec<i16> {
    if channels <= 1 {
        return interleaved.to_vec();
    }
    interleaved
        .chunks_exact(channels)
        .map(|frame| {
            let sum: i32 = frame.iter().map(|s| *s as i32).sum();
            (sum / channels as i32) as i16
        })
        .collect()
}

/// A float sample in -1..1 as a 16-bit sample.
pub fn f32_to_i16(sample: f32) -> i16 {
    (sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16
}

/// A 16-bit sample as a float in -1..1.
pub fn i16_to_f32(sample: i16) -> f32 {
    sample as f32 / i16::MAX as f32
}

/// A streaming resampler for mono 16-bit audio (linear interpolation).
/// Speech survives it well enough; it is not for music.
#[derive(Clone, Debug)]
pub struct Resampler {
    from_hz: u32,
    to_hz: u32,
    /// Position of the next output sample, counted in input samples from the
    /// start of the next chunk and multiplied by `to_hz`, so that it stays a
    /// whole number. A negative value reaches back to `last`.
    pos: i64,
    /// The last sample of the previous chunk.
    last: i16,
}

impl Resampler {
    pub fn new(from_hz: u32, to_hz: u32) -> Self {
        Self {
            from_hz: from_hz.max(1),
            to_hz: to_hz.max(1),
            pos: 0,
            last: 0,
        }
    }

    pub fn from_hz(&self) -> u32 {
        self.from_hz
    }

    pub fn to_hz(&self) -> u32 {
        self.to_hz
    }

    /// Resample one chunk. Chunks may be of any length; the output of a
    /// stream cut into chunks equals the output of the stream in one piece.
    pub fn process(&mut self, input: &[i16]) -> Vec<i16> {
        if input.is_empty() {
            return Vec::new();
        }
        if self.from_hz == self.to_hz {
            return input.to_vec();
        }
        let unit = self.to_hz as i64;
        let step = self.from_hz as i64;
        let n = input.len() as i64;
        let mut out = Vec::with_capacity((n * unit / step) as usize + 2);
        // An output between samples i and i+1 needs both; the one at index -1
        // is `last`. Exactly on a sample, that sample alone is enough.
        let last_pos = (n - 1) * unit;
        while self.pos <= last_pos {
            let i = self.pos.div_euclid(unit);
            let frac = self.pos.rem_euclid(unit);
            let left = if i < 0 { self.last } else { input[i as usize] } as i64;
            let value = if frac == 0 {
                left
            } else {
                let right = input[(i + 1) as usize] as i64;
                // Rounded to the nearest whole sample.
                let scaled = left * unit + (right - left) * frac;
                (scaled + unit / 2).div_euclid(unit)
            };
            out.push(value.clamp(i16::MIN as i64, i16::MAX as i64) as i16);
            self.pos += step;
        }
        self.pos -= n * unit;
        self.last = input[input.len() - 1];
        out
    }
}

/// The half-duplex rule: no microphone audio is sent while the model's voice
/// is playing, nor for [`GATE_HOLD_MS`] after it. Without echo cancelling,
/// an open microphone would hand the model its own voice. `full_duplex`
/// turns the rule off (for headphones).
#[derive(Clone, Debug)]
pub struct MicGate {
    full_duplex: bool,
    hold: Duration,
    /// When the speaker falls silent, as far as is known.
    play_end: Option<Instant>,
}

impl MicGate {
    pub fn new(full_duplex: bool) -> Self {
        Self {
            full_duplex,
            hold: Duration::from_millis(GATE_HOLD_MS),
            play_end: None,
        }
    }

    /// The model sent this much audio; it will play after what is queued.
    pub fn model_audio(&mut self, now: Instant, samples: usize, hz: u32) {
        let length = Duration::from_micros(samples as u64 * 1_000_000 / hz.max(1) as u64);
        let start = match self.play_end {
            Some(end) if end > now => end,
            _ => now,
        };
        self.play_end = Some(start + length);
    }

    /// Playback was cut: the speaker is silent from now.
    pub fn playback_cut(&mut self, now: Instant) {
        self.play_end = Some(now);
    }

    /// May microphone audio be sent now?
    pub fn open(&self, now: Instant) -> bool {
        if self.full_duplex {
            return true;
        }
        match self.play_end {
            Some(end) => now >= end + self.hold,
            None => true,
        }
    }
}

/// Speech waiting to be played, at the output device's sample rate.
#[derive(Debug)]
pub struct PlaybackQueue {
    hz: u32,
    samples: Mutex<VecDeque<i16>>,
    /// Samples of the current reply that have been handed to the device.
    played: AtomicU64,
    reply_ended: AtomicBool,
}

impl PlaybackQueue {
    pub fn new(hz: u32) -> Self {
        Self {
            hz: hz.max(1),
            samples: Mutex::new(VecDeque::new()),
            played: AtomicU64::new(0),
            reply_ended: AtomicBool::new(false),
        }
    }

    pub fn hz(&self) -> u32 {
        self.hz
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, VecDeque<i16>> {
        self.samples.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn push(&self, pcm: &[i16]) {
        if self.reply_ended.swap(false, Ordering::SeqCst) {
            self.played.store(0, Ordering::SeqCst);
        }
        self.lock().extend(pcm.iter().copied());
    }

    /// Fill `out` from the queue; what the queue cannot fill is silence.
    /// Returns how many samples were real.
    pub fn pop_into(&self, out: &mut [i16]) -> usize {
        let mut q = self.lock();
        let n = out.len().min(q.len());
        for (slot, s) in out.iter_mut().zip(q.drain(..n)) {
            *slot = s;
        }
        drop(q);
        for slot in &mut out[n..] {
            *slot = 0;
        }
        self.played.fetch_add(n as u64, Ordering::SeqCst);
        n
    }

    /// Milliseconds still waiting.
    pub fn queued_ms(&self) -> u64 {
        self.lock().len() as u64 * 1000 / self.hz as u64
    }

    /// Milliseconds of the current reply already handed to the device.
    pub fn played_ms(&self) -> u64 {
        self.played.load(Ordering::SeqCst) * 1000 / self.hz as u64
    }

    /// Empty the queue at once. Returns [`PlaybackQueue::played_ms`] and
    /// starts counting afresh.
    pub fn clear(&self) -> u64 {
        self.lock().clear();
        let played = self.played.swap(0, Ordering::SeqCst);
        self.reply_ended.store(false, Ordering::SeqCst);
        played * 1000 / self.hz as u64
    }

    /// The reply is complete: counting starts afresh with the next `push`.
    pub fn mark_reply_end(&self) {
        self.reply_ended.store(true, Ordering::SeqCst);
    }
}

/// Collects microphone audio into chunks of a steady length.
#[derive(Clone, Debug)]
pub struct Chunker {
    size: usize,
    pending: Vec<i16>,
}

impl Chunker {
    /// Chunks of `ms` milliseconds at `hz`.
    pub fn new(hz: u32, ms: u32) -> Self {
        let size = (hz as usize * ms as usize / 1000).max(1);
        Self {
            size,
            pending: Vec::with_capacity(size * 2),
        }
    }

    /// Add samples; returns every chunk that became full.
    pub fn push(&mut self, samples: &[i16]) -> Vec<Vec<i16>> {
        self.pending.extend_from_slice(samples);
        let mut out = Vec::new();
        while self.pending.len() >= self.size {
            let rest = self.pending.split_off(self.size);
            out.push(std::mem::replace(&mut self.pending, rest));
        }
        out
    }
}

#[cfg(feature = "audio")]
pub use device::{open_devices, AudioDevices, DeviceSink};

#[cfg(feature = "audio")]
mod device {
    //! The default microphone and speaker, through `cpal`.

    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::thread::JoinHandle;

    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::SampleFormat;

    use super::{downmix, f32_to_i16, i16_to_f32, AudioSink, Chunker, PlaybackQueue, Resampler};

    /// Milliseconds of microphone audio per chunk handed on.
    const MIC_CHUNK_MS: u32 = 20;

    /// The speaker: resamples to the device's rate and queues.
    pub struct DeviceSink {
        queue: Arc<PlaybackQueue>,
        resampler: Mutex<Resampler>,
    }

    impl AudioSink for DeviceSink {
        fn play(&self, pcm: &[i16], hz: u32) {
            let mut r = self.resampler.lock().unwrap_or_else(|e| e.into_inner());
            if r.from_hz() != hz {
                *r = Resampler::new(hz, self.queue.hz());
            }
            let out = r.process(pcm);
            self.queue.push(&out);
        }

        fn flush(&self) -> u64 {
            self.queue.clear()
        }

        fn reply_done(&self) {
            self.queue.mark_reply_end();
        }
    }

    /// The open devices. Dropping this closes them.
    pub struct AudioDevices {
        sink: Arc<DeviceSink>,
        stop: Option<mpsc::Sender<()>>,
        thread: Option<JoinHandle<()>>,
    }

    impl AudioDevices {
        pub fn sink(&self) -> Arc<DeviceSink> {
            self.sink.clone()
        }
    }

    impl Drop for AudioDevices {
        fn drop(&mut self) {
            // Dropping the sender wakes the device thread, which drops the streams.
            self.stop.take();
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }

    fn describe(what: &str, e: impl std::fmt::Display) -> String {
        format!("{what}: {e}")
    }

    /// Open the default microphone and speaker. `on_mic` receives mono
    /// 16-bit chunks at `mic_hz`, on a device thread.
    pub fn open_devices(
        mic_hz: u32,
        on_mic: impl FnMut(Vec<i16>) + Send + 'static,
    ) -> Result<AudioDevices, String> {
        let (ready_tx, ready_rx) = mpsc::channel::<Result<Arc<PlaybackQueue>, String>>();
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        // The streams are built and kept on one thread: on some systems a
        // stream may not move between threads.
        let thread = std::thread::Builder::new()
            .name("pilot-audio".into())
            .spawn(move || match build_streams(mic_hz, on_mic) {
                Ok((queue, streams)) => {
                    let _ = ready_tx.send(Ok(queue));
                    // Blocks until the sender is dropped.
                    let _ = stop_rx.recv();
                    drop(streams);
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                }
            })
            .map_err(|e| describe("could not start the audio thread", e))?;
        match ready_rx.recv() {
            Ok(Ok(queue)) => {
                let resampler = Mutex::new(Resampler::new(queue.hz(), queue.hz()));
                Ok(AudioDevices {
                    sink: Arc::new(DeviceSink { queue, resampler }),
                    stop: Some(stop_tx),
                    thread: Some(thread),
                })
            }
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => Err("the audio thread ended before the devices opened".to_string()),
        }
    }

    type Streams = (cpal::Stream, cpal::Stream);

    fn build_streams(
        mic_hz: u32,
        mut on_mic: impl FnMut(Vec<i16>) + Send + 'static,
    ) -> Result<(Arc<PlaybackQueue>, Streams), String> {
        let host = cpal::default_host();
        let input = host
            .default_input_device()
            .ok_or("no microphone was found")?;
        let output = host.default_output_device().ok_or("no speaker was found")?;

        let in_supported = input
            .default_input_config()
            .map_err(|e| describe("the microphone gave no format", e))?;
        let out_supported = output
            .default_output_config()
            .map_err(|e| describe("the speaker gave no format", e))?;
        let in_format = in_supported.sample_format();
        let out_format = out_supported.sample_format();
        let in_config: cpal::StreamConfig = in_supported.into();
        let out_config: cpal::StreamConfig = out_supported.into();

        let in_channels = in_config.channels as usize;
        let in_rate = in_config.sample_rate;
        let mut resampler = Resampler::new(in_rate, mic_hz);
        let mut chunker = Chunker::new(mic_hz, MIC_CHUNK_MS);
        let mut mic = move |mono: Vec<i16>| {
            for chunk in chunker.push(&resampler.process(&mono)) {
                on_mic(chunk);
            }
        };
        let in_stream = match in_format {
            SampleFormat::F32 => input.build_input_stream(
                in_config,
                move |data: &[f32], _: &cpal::InputCallbackInfo| {
                    let samples: Vec<i16> = data.iter().map(|s| f32_to_i16(*s)).collect();
                    mic(downmix(&samples, in_channels));
                },
                |_e: cpal::Error| {},
                None,
            ),
            SampleFormat::I16 => input.build_input_stream(
                in_config,
                move |data: &[i16], _: &cpal::InputCallbackInfo| mic(downmix(data, in_channels)),
                |_e: cpal::Error| {},
                None,
            ),
            other => {
                return Err(format!(
                    "the microphone's sample format ({other:?}) is not handled"
                ))
            }
        }
        .map_err(|e| describe("the microphone could not be opened", e))?;

        let out_channels = out_config.channels as usize;
        let queue = Arc::new(PlaybackQueue::new(out_config.sample_rate));
        let q = queue.clone();
        let mut mono: Vec<i16> = Vec::new();
        let out_stream = match out_format {
            SampleFormat::F32 => output.build_output_stream(
                out_config,
                move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                    mono.resize(data.len() / out_channels.max(1), 0);
                    q.pop_into(&mut mono);
                    for (frame, s) in data.chunks_mut(out_channels.max(1)).zip(mono.iter()) {
                        frame.fill(i16_to_f32(*s));
                    }
                },
                |_e: cpal::Error| {},
                None,
            ),
            SampleFormat::I16 => output.build_output_stream(
                out_config,
                move |data: &mut [i16], _: &cpal::OutputCallbackInfo| {
                    mono.resize(data.len() / out_channels.max(1), 0);
                    q.pop_into(&mut mono);
                    for (frame, s) in data.chunks_mut(out_channels.max(1)).zip(mono.iter()) {
                        frame.fill(*s);
                    }
                },
                |_e: cpal::Error| {},
                None,
            ),
            other => {
                return Err(format!(
                    "the speaker's sample format ({other:?}) is not handled"
                ))
            }
        }
        .map_err(|e| describe("the speaker could not be opened", e))?;

        in_stream
            .play()
            .map_err(|e| describe("the microphone could not be started", e))?;
        out_stream
            .play()
            .map_err(|e| describe("the speaker could not be started", e))?;
        Ok((queue, (in_stream, out_stream)))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::sync::atomic::{AtomicUsize, Ordering};

        /// Opens the real microphone and speaker for one second. Run by hand:
        /// `cargo test -- --ignored devices_open`.
        #[test]
        #[ignore = "opens the microphone and the speaker"]
        fn devices_open_and_the_microphone_delivers() {
            let heard = Arc::new(AtomicUsize::new(0));
            let h = heard.clone();
            let devices = open_devices(16_000, move |chunk| {
                h.fetch_add(chunk.len(), Ordering::SeqCst);
            })
            .expect("devices open");
            devices.sink().play(&[0i16; 2400], 24_000);
            std::thread::sleep(std::time::Duration::from_secs(1));
            assert!(
                heard.load(Ordering::SeqCst) > 8_000,
                "about a second of 16 kHz audio"
            );
            assert_eq!(
                devices.sink().flush() / 10,
                10,
                "100 ms of silence was played"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_rate_passes_through() {
        let mut r = Resampler::new(16_000, 16_000);
        assert_eq!(r.process(&[1, 2, 3]), vec![1, 2, 3]);
    }

    #[test]
    fn downsampling_gives_the_right_count_and_keeps_a_ramp() {
        // 48 kHz -> 16 kHz: every third sample.
        let input: Vec<i16> = (0..480).map(|i| i as i16 * 10).collect();
        let mut r = Resampler::new(48_000, 16_000);
        let out = r.process(&input);
        assert_eq!(out.len(), 160);
        assert_eq!(&out[..4], &[0, 30, 60, 90]);
    }

    #[test]
    fn upsampling_interpolates() {
        // 24 kHz -> 48 kHz: one new sample between each pair.
        let mut r = Resampler::new(24_000, 48_000);
        let out = r.process(&[0, 100, 200, 300]);
        assert_eq!(out, vec![0, 50, 100, 150, 200, 250, 300]);
    }

    #[test]
    fn chunked_input_equals_whole_input() {
        let input: Vec<i16> = (0..1000).map(|i| ((i * 37) % 2000 - 1000) as i16).collect();
        for (from, to) in [
            (48_000, 16_000),
            (44_100, 16_000),
            (24_000, 48_000),
            (16_000, 24_000),
        ] {
            let mut whole = Resampler::new(from, to);
            let expected = whole.process(&input);
            let mut pieces = Resampler::new(from, to);
            let mut got = Vec::new();
            for chunk in input.chunks(73) {
                got.extend(pieces.process(chunk));
            }
            // The whole-input run cannot emit the samples that need a right
            // neighbour beyond its end; the chunked run is in the same position.
            assert_eq!(got, expected, "{from} -> {to}");
            let ideal = input.len() as f64 * to as f64 / from as f64;
            assert!(
                (got.len() as f64 - ideal).abs() <= 2.0,
                "{from} -> {to}: {} vs {ideal}",
                got.len()
            );
        }
    }

    #[test]
    fn downmix_averages_channels() {
        assert_eq!(downmix(&[100, 300, -50, 50], 2), vec![200, 0]);
        assert_eq!(downmix(&[7, 8], 1), vec![7, 8]);
    }

    #[test]
    fn sample_conversion_clamps() {
        assert_eq!(f32_to_i16(2.0), i16::MAX);
        assert_eq!(f32_to_i16(-2.0), -i16::MAX);
        assert_eq!(f32_to_i16(0.0), 0);
        assert!((i16_to_f32(i16::MAX) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn the_gate_shuts_while_the_model_speaks_and_a_little_after() {
        let t0 = Instant::now();
        let mut gate = MicGate::new(false);
        assert!(gate.open(t0), "nothing is playing");
        // one second of model audio at 24 kHz
        gate.model_audio(t0, 24_000, 24_000);
        assert!(!gate.open(t0 + Duration::from_millis(500)));
        assert!(
            !gate.open(t0 + Duration::from_millis(1100)),
            "still inside the hold"
        );
        assert!(gate.open(t0 + Duration::from_millis(1200)));
        // more audio arriving early queues behind what is playing
        gate.model_audio(t0 + Duration::from_millis(100), 24_000, 24_000);
        assert!(!gate.open(t0 + Duration::from_millis(2100)));
        assert!(gate.open(t0 + Duration::from_millis(2200)));
    }

    #[test]
    fn cutting_playback_opens_the_gate_after_the_hold() {
        let t0 = Instant::now();
        let mut gate = MicGate::new(false);
        gate.model_audio(t0, 240_000, 24_000); // ten seconds
        gate.playback_cut(t0 + Duration::from_millis(300));
        assert!(!gate.open(t0 + Duration::from_millis(400)));
        assert!(gate.open(t0 + Duration::from_millis(500)));
    }

    #[test]
    fn full_duplex_never_shuts_the_gate() {
        let t0 = Instant::now();
        let mut gate = MicGate::new(true);
        gate.model_audio(t0, 240_000, 24_000);
        assert!(gate.open(t0 + Duration::from_millis(10)));
    }

    #[test]
    fn the_queue_plays_counts_and_clears_at_once() {
        let q = PlaybackQueue::new(1000); // one sample per millisecond
        q.push(&[5; 300]);
        assert_eq!(q.queued_ms(), 300);
        let mut out = [0i16; 100];
        assert_eq!(q.pop_into(&mut out), 100);
        assert_eq!(out[99], 5);
        assert_eq!(q.played_ms(), 100);
        // interruption: nothing more comes out
        assert_eq!(q.clear(), 100);
        assert_eq!(q.queued_ms(), 0);
        let mut out = [9i16; 50];
        assert_eq!(q.pop_into(&mut out), 0);
        assert_eq!(out, [0i16; 50], "an empty queue plays silence");
        assert_eq!(q.played_ms(), 0);
    }

    #[test]
    fn a_new_reply_starts_the_count_again() {
        let q = PlaybackQueue::new(1000);
        q.push(&[1; 40]);
        let mut out = [0i16; 40];
        q.pop_into(&mut out);
        assert_eq!(q.played_ms(), 40);
        q.mark_reply_end();
        assert_eq!(
            q.played_ms(),
            40,
            "the count stays until the next reply starts"
        );
        q.push(&[1; 10]);
        assert_eq!(q.played_ms(), 0);
    }

    #[test]
    fn the_chunker_hands_out_steady_chunks() {
        let mut c = Chunker::new(16_000, 20); // 320 samples
        assert!(c.push(&[0; 300]).is_empty());
        let chunks = c.push(&[0; 400]);
        assert_eq!(chunks.len(), 2);
        assert!(chunks.iter().all(|c| c.len() == 320));
        assert_eq!(c.push(&[0; 260]).len(), 1);
    }

    #[test]
    fn the_null_sink_plays_nothing() {
        let s = NullSink;
        s.play(&[1, 2, 3], 24_000);
        s.reply_done();
        assert_eq!(s.flush(), 0);
    }
}
