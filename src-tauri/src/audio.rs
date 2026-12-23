//! Audio output through cpal (CoreAudio on macOS).
//!
//! The cpal stream lives on one thread for the life of the app (so nothing else has to care
//! whether the platform's stream type can move between threads). That thread serves
//! [`Request`]s: start with the engine, list devices, switch device or buffer size.
//!
//! Switching never loses the engine: the callback keeps it in a [`Holder`] that hands it back
//! when the old stream is dropped, even if that device had stopped calling us.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, SampleFormat, StreamConfig, SupportedBufferSize};
use serde::Serialize;
use subsuelo_engine::{Engine, Timing};

use crate::link::Follower;

/// Buffer size we ask the driver for by default. 256 frames is about 5 ms at 48 kHz.
const PREFERRED_BUFFER: u32 = 256;
/// Master pair + 7 stem pairs.
const MAX_OUTPUT_CHANNELS: u16 = 18;

#[derive(Debug, Clone, Serialize)]
pub struct AudioInfo {
    pub device: String,
    pub sample_rate: u32,
    pub channels: u16,
    /// Frames per callback, or "default" when the driver chooses.
    pub buffer: String,
    pub error: Option<String>,
}

impl AudioInfo {
    pub(crate) fn failed(msg: String) -> Self {
        Self {
            device: "none".into(),
            sample_rate: 48000,
            channels: 2,
            buffer: "-".into(),
            error: Some(msg),
        }
    }
}

/// An output device as the settings panel shows it.
#[derive(Debug, Clone, Serialize)]
pub struct DeviceInfo {
    pub name: String,
    pub is_default: bool,
    /// Runs at the engine's sample rate (switching to it keeps everything in tune).
    pub usable: bool,
    /// Buffer sizes the driver accepts, if it says.
    pub buffer_min: Option<u32>,
    pub buffer_max: Option<u32>,
}

/// What runs inside the audio callback: the engine, and optionally an external clock to follow.
pub struct Realtime {
    pub engine: Engine,
    pub follow: Option<Follower>,
}

/// The audio input that feeds REC.
#[derive(Debug, Clone, Serialize)]
pub struct InputInfo {
    pub device: String,
    pub channels: u16,
    pub sample_rate: u32,
    /// The device's own rate, when it differs and is converted on the way in.
    pub device_rate: u32,
}

/// Measured by the input callback, read by capture: time from the converter to our callback.
#[derive(Default)]
pub struct InputStats {
    pub latency_nanos: AtomicU64,
    /// Callbacks seen with any non-zero sample (macOS delivers silence when mic access is denied).
    pub heard: AtomicU64,
    pub callbacks: AtomicU64,
}

type InputSlot = Arc<Mutex<Option<rtrb::Producer<[f32; subsuelo_engine::INPUT_CHANNELS]>>>>;

pub enum Request {
    /// Where input frames go (the engine's input queue), and stats to update. Sent once at start.
    InputQueue(
        rtrb::Producer<[f32; subsuelo_engine::INPUT_CHANNELS]>,
        Arc<InputStats>,
    ),
    /// Open (or switch) the input. `None`: keep the open one, or open the default.
    /// `Some("")`: the system default. `Some(name)`: that device.
    Input {
        device: Option<String>,
        reply: mpsc::Sender<Result<InputInfo, String>>,
    },
    InputDevices(mpsc::Sender<Vec<String>>),
    /// Begin playing with this engine (built at `AudioInfo::sample_rate`).
    Start(Box<Realtime>),
    Devices(mpsc::Sender<Vec<DeviceInfo>>),
    /// `device`: a name from `Devices`, or `None` for the system default. `buffer`: frames,
    /// or `None` to let the driver choose.
    Configure {
        device: Option<String>,
        buffer: Option<u32>,
        reply: mpsc::Sender<Result<AudioInfo, String>>,
    },
}

type Slot = Arc<Mutex<Option<Realtime>>>;

/// Owns the engine inside the callback; gives it back to the slot when the stream is dropped.
struct Holder {
    rt: Option<Realtime>,
    slot: Slot,
}

impl Drop for Holder {
    fn drop(&mut self) {
        if let Some(rt) = self.rt.take() {
            if let Ok(mut s) = self.slot.lock() {
                *s = Some(rt);
            }
        }
    }
}

fn device_name(d: &cpal::Device) -> String {
    d.description()
        .map(|d| d.name().to_string())
        .unwrap_or_else(|_| "output".into())
}

/// Opens the default output device. Returns what was found and the request channel: send
/// `Request::Start` with the engine and the stream starts. If opening failed,
/// `AudioInfo::error` says why and starting does nothing.
pub fn start() -> (AudioInfo, mpsc::Sender<Request>) {
    let (info_tx, info_rx) = mpsc::channel::<AudioInfo>();
    let (req_tx, req_rx) = mpsc::channel::<Request>();

    std::thread::Builder::new()
        .name("subsuelo-audio".into())
        .spawn(move || {
            let host = cpal::default_host();
            let opened = host
                .default_output_device()
                .ok_or_else(|| "no audio output device found".to_string())
                .and_then(|d| {
                    let (config, info) = output_config(&d, None, None)?;
                    Ok((d, config, info))
                });
            let (mut device, mut config, mut info) = match opened {
                Ok(v) => v,
                Err(e) => {
                    let _ = info_tx.send(AudioInfo::failed(e));
                    // Still answer device lists, so the user can see what's there.
                    for req in req_rx {
                        if let Request::Devices(reply) = req {
                            let _ = reply.send(list_devices(&host, 48_000));
                        }
                    }
                    return;
                }
            };
            let sample_rate = info.sample_rate;
            let _ = info_tx.send(info.clone());
            let slot: Slot = Arc::new(Mutex::new(None));
            let mut stream: Option<cpal::Stream> = None;
            let input_slot: InputSlot = Arc::new(Mutex::new(None));
            let mut input_stats = Arc::new(InputStats::default());
            let mut input_stream: Option<OpenInput> = None;

            for req in req_rx {
                match req {
                    Request::Start(rt) => {
                        *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(*rt);
                        match open_stream(&device, &mut config, &slot) {
                            Ok(s) => stream = Some(s),
                            Err(e) => eprintln!("audio: {e}"),
                        }
                    }
                    Request::Devices(reply) => {
                        let _ = reply.send(list_devices(&host, sample_rate));
                    }
                    Request::InputQueue(queue, stats) => {
                        *input_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(queue);
                        input_stats = stats;
                    }
                    Request::InputDevices(reply) => {
                        let names = host
                            .input_devices()
                            .map(|it| it.map(|d| device_name(&d)).collect())
                            .unwrap_or_default();
                        let _ = reply.send(names);
                    }
                    Request::Input {
                        device: name,
                        reply,
                    } => {
                        // No name: keep whatever input is open (REC), else open the default.
                        if let (Some(open), None) = (&input_stream, &name) {
                            let _ = reply.send(Ok(open.info.clone()));
                            continue;
                        }
                        // An empty name means the system default, explicitly.
                        let name = name.filter(|n| !n.is_empty());
                        close_input(&mut input_stream, &input_slot);
                        let buffer = input_buffer(&config);
                        let result = open_input(
                            &host,
                            name.as_deref(),
                            sample_rate,
                            buffer,
                            &input_slot,
                            &input_stats,
                        );
                        let _ = reply.send(match result {
                            Ok((stream, info)) => {
                                input_stream = Some(OpenInput {
                                    _stream: stream,
                                    info: info.clone(),
                                    name,
                                    buffer,
                                });
                                Ok(info)
                            }
                            Err(e) => Err(e),
                        });
                    }
                    Request::Configure {
                        device: name,
                        buffer,
                        reply,
                    } => {
                        let wanted = match &name {
                            None => host.default_output_device(),
                            Some(n) => host
                                .output_devices()
                                .ok()
                                .and_then(|mut it| it.find(|d| device_name(d) == *n)),
                        };
                        let Some(new_device) = wanted else {
                            let _ = reply.send(Err(format!(
                                "{} is not connected",
                                name.unwrap_or("The default output".into())
                            )));
                            continue;
                        };
                        let (mut new_config, new_info) =
                            match output_config(&new_device, Some(sample_rate), buffer) {
                                Ok(v) => v,
                                Err(e) => {
                                    let _ = reply.send(Err(e));
                                    continue;
                                }
                            };
                        // Stop the old stream: its callback hands the engine back to the slot.
                        drop(stream.take());
                        let deadline = Instant::now() + Duration::from_secs(1);
                        while slot.lock().map(|s| s.is_none()).unwrap_or(false)
                            && Instant::now() < deadline
                        {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        match open_stream(&new_device, &mut new_config, &slot) {
                            Ok(s) => {
                                stream = Some(s);
                                device = new_device;
                                config = new_config;
                                info = AudioInfo {
                                    buffer: buffer_label(&config),
                                    ..new_info
                                };
                                // The input follows, or a live voice would keep waiting for the
                                // old, bigger buffer (at launch the input opens first, at the
                                // default size, and only then is the saved size applied).
                                let buffer = input_buffer(&config);
                                if input_stream.as_ref().is_some_and(|i| i.buffer != buffer) {
                                    let name = close_input(&mut input_stream, &input_slot);
                                    match open_input(
                                        &host,
                                        name.as_deref(),
                                        sample_rate,
                                        buffer,
                                        &input_slot,
                                        &input_stats,
                                    ) {
                                        Ok((stream, info)) => {
                                            input_stream = Some(OpenInput {
                                                _stream: stream,
                                                info,
                                                name,
                                                buffer,
                                            })
                                        }
                                        Err(e) => eprintln!("audio input: {e}"),
                                    }
                                }
                                let _ = reply.send(Ok(info.clone()));
                            }
                            Err(e) => {
                                // Go back to what worked.
                                if let Ok(s) = open_stream(&device, &mut config, &slot) {
                                    stream = Some(s);
                                }
                                let _ = reply.send(Err(e));
                            }
                        }
                    }
                }
            }
        })
        .expect("spawn audio thread");

    let info = info_rx
        .recv()
        .unwrap_or_else(|_| AudioInfo::failed("audio thread ended".into()));
    (info, req_tx)
}

/// The input that is open now, and what it was opened with (to open it again the same way).
struct OpenInput {
    _stream: cpal::Stream,
    info: InputInfo,
    /// As asked for: `None` is the system default.
    name: Option<String>,
    buffer: u32,
}

/// Small input buffers like the output's: less to wait for when monitoring.
fn input_buffer(output: &StreamConfig) -> u32 {
    match output.buffer_size {
        BufferSize::Fixed(n) => n,
        BufferSize::Default => PREFERRED_BUFFER,
    }
}

/// Close the open input, if any, and wait for its callback to hand the queue back to the slot.
/// Returns the device name it had been opened with.
fn close_input(open: &mut Option<OpenInput>, slot: &InputSlot) -> Option<String> {
    let name = open.take().and_then(|i| i.name);
    let deadline = Instant::now() + Duration::from_secs(1);
    while slot.lock().map(|s| s.is_none()).unwrap_or(false) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    name
}

/// Owns the input queue inside the input callback; gives it back when the stream is dropped.
struct InputHolder {
    queue: Option<rtrb::Producer<[f32; subsuelo_engine::INPUT_CHANNELS]>>,
    slot: InputSlot,
}

impl Drop for InputHolder {
    fn drop(&mut self) {
        if let Some(q) = self.queue.take() {
            if let Ok(mut s) = self.slot.lock() {
                *s = Some(q);
            }
        }
    }
}

/// Open an input at the engine's sample rate (recordings must match the engine's clock).
fn open_input(
    host: &cpal::Host,
    name: Option<&str>,
    sample_rate: u32,
    buffer: u32,
    slot: &InputSlot,
    stats: &Arc<InputStats>,
) -> Result<(cpal::Stream, InputInfo), String> {
    let device = match name {
        None => host
            .default_input_device()
            .ok_or("no audio input found (connect an interface or allow the microphone)")?,
        Some(n) => host
            .input_devices()
            .ok()
            .and_then(|mut it| it.find(|d| device_name(d) == n))
            .ok_or_else(|| format!("{n} is not connected"))?,
    };
    let dname = device_name(&device);
    let configs: Vec<_> = device
        .supported_input_configs()
        .map_err(|e| format!("{dname}: {e}"))?
        .filter(|c| c.sample_format() == SampleFormat::F32)
        .collect();
    // The engine's rate if the device has it; else its own default rate, converted on the way in
    // (a MacBook's built-in microphone often runs at 48 kHz while headphones run at 44.1).
    let supported = match configs
        .iter()
        .find_map(|c| (*c).try_with_sample_rate(sample_rate))
    {
        Some(c) => c,
        None => {
            let rate = device
                .default_input_config()
                .map(|c| c.sample_rate())
                .ok()
                .filter(|r| {
                    configs
                        .iter()
                        .any(|c| (*c).try_with_sample_rate(*r).is_some())
                })
                .or_else(|| configs.first().map(|c| c.max_sample_rate()))
                .ok_or_else(|| format!("{dname} has no 32-bit float input"))?;
            configs
                .iter()
                .find_map(|c| (*c).try_with_sample_rate(rate))
                .ok_or_else(|| format!("{dname} has no 32-bit float input"))?
        }
    };
    let device_rate = supported.sample_rate();
    let range = *supported.buffer_size();
    let mut config: StreamConfig = supported.into();
    if let SupportedBufferSize::Range { min, max } = range {
        config.buffer_size = BufferSize::Fixed(buffer.clamp(min, max));
    }
    let channels = config.channels as usize;
    let build = |config: StreamConfig| {
        let mut holder = InputHolder {
            queue: None,
            slot: slot.clone(),
        };
        let cb_slot = slot.clone();
        let cb_stats = stats.clone();
        let mut conv = RateConverter::new(device_rate, sample_rate);
        let stream = device
            .build_input_stream(
                config,
                move |data: &[f32], info: &cpal::InputCallbackInfo| {
                    if holder.queue.is_none() {
                        if let Ok(mut s) = cb_slot.try_lock() {
                            holder.queue = s.take();
                        }
                    }
                    let Some(q) = holder.queue.as_mut() else {
                        return;
                    };
                    let ts = info.timestamp();
                    let latency = ts.callback.duration_since(ts.capture);
                    cb_stats
                        .latency_nanos
                        .store(latency.as_nanos() as u64, Ordering::Relaxed);
                    cb_stats.callbacks.fetch_add(1, Ordering::Relaxed);
                    let mut loud = false;
                    for frame in data.chunks(channels.max(1)) {
                        let mut f = [0.0f32; subsuelo_engine::INPUT_CHANNELS];
                        for (c, x) in frame
                            .iter()
                            .take(subsuelo_engine::INPUT_CHANNELS)
                            .enumerate()
                        {
                            f[c] = *x;
                            loud |= *x != 0.0;
                        }
                        // Full queue: the engine isn't running; drop rather than block.
                        conv.push(f, |out| {
                            let _ = q.push(out);
                        });
                    }
                    if loud {
                        cb_stats.heard.fetch_add(1, Ordering::Relaxed);
                    }
                },
                |err: cpal::Error| eprintln!("audio input error: {err}"),
                None,
            )
            .map_err(|e| format!("can't open {dname}: {e}"))?;
        Ok::<_, String>(stream)
    };
    let stream = match build(config) {
        Ok(s) => s,
        Err(e) if config.buffer_size != BufferSize::Default => {
            eprintln!("audio input: fixed buffer refused ({e}), using the driver default");
            config.buffer_size = BufferSize::Default;
            build(config)?
        }
        Err(e) => return Err(e),
    };
    stream
        .play()
        .map_err(|e| format!("can't start {dname}: {e}"))?;
    Ok((
        stream,
        InputInfo {
            device: dname,
            channels: channels as u16,
            sample_rate,
            device_rate,
        },
    ))
}

type InFrame = [f32; subsuelo_engine::INPUT_CHANNELS];

/// Converts input frames from the device's rate to the engine's, in the callback (no allocation).
/// Cubic (Catmull-Rom) interpolation: clean enough for voices and instruments.
/// At equal rates it passes frames straight through.
struct RateConverter {
    /// Input frames per output frame.
    step: f64,
    /// Where the next output falls between `hist[1]` and `hist[2]` (0..1).
    pos: f64,
    hist: [InFrame; 4],
    primed: usize,
}

impl RateConverter {
    fn new(from: u32, to: u32) -> Self {
        Self {
            step: from as f64 / to.max(1) as f64,
            pos: 0.0,
            hist: [[0.0; subsuelo_engine::INPUT_CHANNELS]; 4],
            primed: 0,
        }
    }

    fn push(&mut self, f: InFrame, mut out: impl FnMut(InFrame)) {
        if self.step == 1.0 {
            out(f);
            return;
        }
        self.hist.rotate_left(1);
        self.hist[3] = f;
        if self.primed < 3 {
            self.primed += 1;
            return;
        }
        while self.pos < 1.0 {
            let t = self.pos as f32;
            let [a, b, c, d] = &self.hist;
            let mut o = [0.0; subsuelo_engine::INPUT_CHANNELS];
            for ch in 0..o.len() {
                let (p0, p1, p2, p3) = (a[ch], b[ch], c[ch], d[ch]);
                o[ch] = p1
                    + 0.5
                        * t
                        * (p2 - p0
                            + t * (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3
                                + t * (3.0 * (p1 - p2) + p3 - p0)));
            }
            out(o);
            self.pos += self.step;
        }
        self.pos -= 1.0;
    }
}

fn buffer_label(config: &StreamConfig) -> String {
    match config.buffer_size {
        BufferSize::Fixed(n) => n.to_string(),
        BufferSize::Default => "default".into(),
    }
}

/// A 32-bit float, stereo-or-more config for `device`, at `rate` if given (else its default),
/// with `buffer` frames if the driver allows it (else our preferred size, else its default).
fn output_config(
    device: &cpal::Device,
    rate: Option<u32>,
    buffer: Option<u32>,
) -> Result<(StreamConfig, AudioInfo), String> {
    let name = device_name(device);
    // The default config gives the rate when none is asked for; then take the config with the
    // most channels (up to 16) at that rate, so stem outputs can reach every pair the device has.
    let default = device
        .default_output_config()
        .map_err(|e| format!("{name}: {e}"))?;
    let sr = rate.unwrap_or(default.sample_rate());
    let best = device
        .supported_output_configs()
        .map_err(|e| format!("{name}: {e}"))?
        .filter(|c| {
            c.sample_format() == SampleFormat::F32
                && c.channels() >= 2
                && c.channels() <= MAX_OUTPUT_CHANNELS
        })
        .filter_map(|c| c.try_with_sample_rate(sr))
        .max_by_key(|c| c.channels());
    let supported = match (best, rate) {
        (Some(c), _) => c,
        (None, None) => default,
        (None, Some(sr)) => {
            return Err(format!("{name} can't run at {:.1} kHz, the rate Subsuelo started with. Restart Subsuelo with it as the system output to use it.", sr as f32 / 1000.0))
        }
    };
    if supported.sample_format() != SampleFormat::F32 {
        return Err(format!(
            "{name} uses {:?} samples; only 32-bit float is supported for now",
            supported.sample_format()
        ));
    }
    let want = buffer.unwrap_or(PREFERRED_BUFFER);
    let buffer_size = match supported.buffer_size() {
        SupportedBufferSize::Range { min, max } if (*min..=*max).contains(&want) => {
            BufferSize::Fixed(want)
        }
        _ if buffer.is_some() => {
            return Err(format!("{name} doesn't accept a {want}-frame buffer"))
        }
        _ => BufferSize::Default,
    };
    let mut config: StreamConfig = supported.into();
    config.buffer_size = buffer_size;
    let info = AudioInfo {
        device: name,
        sample_rate: config.sample_rate,
        channels: config.channels,
        buffer: buffer_label(&config),
        error: None,
    };
    Ok((config, info))
}

fn list_devices(host: &cpal::Host, sample_rate: u32) -> Vec<DeviceInfo> {
    let default = host.default_output_device().map(|d| device_name(&d));
    let Ok(devices) = host.output_devices() else {
        return Vec::new();
    };
    devices
        .map(|d| {
            let name = device_name(&d);
            let ranges: Vec<_> = d
                .supported_output_configs()
                .map(|c| {
                    c.filter(|c| c.sample_format() == SampleFormat::F32 && c.channels() >= 2)
                        .collect()
                })
                .unwrap_or_default();
            let at_rate = ranges
                .iter()
                .find(|c| c.min_sample_rate() <= sample_rate && sample_rate <= c.max_sample_rate());
            let (buffer_min, buffer_max) = match at_rate.map(|c| *c.buffer_size()) {
                Some(SupportedBufferSize::Range { min, max }) => (Some(min), Some(max)),
                _ => (None, None),
            };
            DeviceInfo {
                is_default: default.as_deref() == Some(name.as_str()),
                usable: at_rate.is_some(),
                buffer_min,
                buffer_max,
                name,
            }
        })
        .collect()
}

/// Build and start a stream that takes the engine from `slot`. If the driver refuses a fixed
/// buffer size, falls back to its default (and updates `config`).
fn open_stream(
    device: &cpal::Device,
    config: &mut StreamConfig,
    slot: &Slot,
) -> Result<cpal::Stream, String> {
    let stream = match build_stream(device, *config, slot) {
        Ok(s) => s,
        Err(e) if config.buffer_size != BufferSize::Default => {
            eprintln!("audio: fixed buffer refused ({e}), using the driver default");
            config.buffer_size = BufferSize::Default;
            build_stream(device, *config, slot)
                .map_err(|e| format!("could not open the output stream: {e}"))?
        }
        Err(e) => return Err(format!("could not open the output stream: {e}")),
    };
    stream
        .play()
        .map_err(|e| format!("could not start the stream: {e}"))?;
    Ok(stream)
}

fn build_stream(
    device: &cpal::Device,
    config: StreamConfig,
    slot: &Slot,
) -> Result<cpal::Stream, String> {
    let channels = config.channels as usize;
    let sample_rate = config.sample_rate as f64;
    let (status, err_status) = {
        let s = slot.lock().map_err(|_| "engine slot poisoned")?;
        let rt = s.as_ref().ok_or("no engine to play")?;
        (rt.engine.status(), rt.engine.status())
    };
    let cb_slot = slot.clone();
    let mut holder = Holder {
        rt: None,
        slot: slot.clone(),
    };

    device
        .build_output_stream(
            config,
            move |data: &mut [f32], info: &cpal::OutputCallbackInfo| {
                if holder.rt.is_none() {
                    // First callback only: take the engine out of the slot (one uncontended lock).
                    if let Ok(mut s) = cb_slot.try_lock() {
                        holder.rt = s.take();
                    }
                }
                let Some(Realtime { engine, follow }) = holder.rt.as_mut() else {
                    data.fill(0.0);
                    return;
                };
                let t0 = Instant::now();
                // Tell the MIDI thread which engine frame starts now and when it will be heard.
                let ts = info.timestamp();
                let latency_nanos = ts.playback.duration_since(ts.callback).as_nanos() as u64;
                let frame = engine.frame_count();
                status.set_timing(Timing {
                    frame,
                    nanos: crate::clock::now_nanos(),
                    latency_nanos,
                });
                // Ableton Link (when on): line this block up with the session's beat and tempo.
                if let Some(sync) = follow.as_mut().and_then(|f| f(frame, latency_nanos)) {
                    engine.follow(sync);
                }
                engine.process_interleaved(data, channels);
                let budget = (data.len() / channels.max(1)) as f64 / sample_rate;
                status.set_load((t0.elapsed().as_secs_f64() / budget) as f32);
            },
            move |err: cpal::Error| match err.kind() {
                cpal::ErrorKind::Xrun => err_status.add_xrun(),
                _ => eprintln!("audio stream error: {err}"),
            },
            None,
        )
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dropping the callback (as dropping a stream does) returns the engine to the slot.
    #[test]
    fn the_engine_comes_back_when_the_callback_is_dropped() {
        let slot: Slot = Arc::new(Mutex::new(None));
        let (engine, _h) = Engine::new(48_000.0);
        let mut holder = Holder {
            rt: None,
            slot: slot.clone(),
        };
        holder.rt = Some(Realtime {
            engine,
            follow: None,
        });
        let callback = move || holder.rt.is_some();
        assert!(slot.lock().unwrap().is_none());
        drop(callback);
        assert!(slot.lock().unwrap().is_some());
    }
}

#[cfg(test)]
mod rate_tests {
    use super::*;

    fn run(from: u32, to: u32, secs: f64) -> Vec<f32> {
        let mut c = RateConverter::new(from, to);
        let mut out = Vec::new();
        for i in 0..(from as f64 * secs) as usize {
            let x = (2.0 * std::f64::consts::PI * 440.0 * i as f64 / from as f64).sin() as f32;
            let mut f = [0.0; subsuelo_engine::INPUT_CHANNELS];
            f[0] = x;
            c.push(f, |o| out.push(o[0]));
        }
        out
    }

    #[test]
    fn equal_rates_pass_through() {
        let mut c = RateConverter::new(48_000, 48_000);
        let mut n = 0;
        for _ in 0..100 {
            c.push([0.5; subsuelo_engine::INPUT_CHANNELS], |o| {
                assert_eq!(o[0], 0.5);
                n += 1;
            });
        }
        assert_eq!(n, 100);
    }

    #[test]
    fn a_48k_mic_into_a_44k_engine_keeps_length_and_pitch() {
        let out = run(48_000, 44_100, 1.0);
        assert!((out.len() as i64 - 44_100).abs() <= 3, "{}", out.len());
        // No overshoot, and still 440 cycles a second.
        assert!(out.iter().all(|y| y.abs() < 1.02));
        let crossings = out.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        assert!((crossings as i64 - 440).abs() <= 1, "{crossings}");
    }

    #[test]
    fn a_44k_mic_into_a_48k_engine() {
        let out = run(44_100, 48_000, 1.0);
        assert!((out.len() as i64 - 48_000).abs() <= 3, "{}", out.len());
        let crossings = out.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        assert!((crossings as i64 - 440).abs() <= 1, "{crossings}");
    }
}
