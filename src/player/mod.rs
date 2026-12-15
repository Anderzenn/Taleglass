//! Audio playback.
//!
//! ffmpeg decodes the book (any format it knows, including several files joined together),
//! applies the speed change with its `atempo` filter so voices keep their pitch, and writes
//! 32-bit float samples to a pipe. cpal plays those samples on the chosen output device.
//!
//! Every seek or speed change starts a new ffmpeg process and bumps a "generation" number;
//! the audio callback throws away any samples left over from an older generation.

pub mod wave;

use anyhow::{anyhow, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};
use crossbeam_channel::{bounded, Receiver, Sender};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// What to play.
#[derive(Clone, Debug)]
pub enum Source {
    File(PathBuf),
    /// Several files played back to back (a folder of MP3s).
    Files(Vec<PathBuf>),
}

struct Chunk {
    generation: u64,
    samples: Vec<f32>,
    end: bool,
}

/// State shared with the audio callback.
struct Shared {
    generation: AtomicU64,
    frames: AtomicU64,
    paused: AtomicBool,
    ended: AtomicBool,
    volume: AtomicU32,
}

struct Output {
    _stream: cpal::Stream,
    rate: u32,
    channels: u16,
    tx: Sender<Chunk>,
}

struct Current {
    source: Source,
    concat_list: Option<PathBuf>,
    /// Book position at which the current generation started.
    base_ms: i64,
    speed: f32,
}

pub struct Player {
    shared: Arc<Shared>,
    output: Option<Output>,
    current: Option<Current>,
    decoder: Option<(Child, thread::JoinHandle<()>)>,
    tmp_dir: PathBuf,
    device_name: String,
    last_error: Arc<Mutex<Option<String>>>,
}

impl Player {
    pub fn new(tmp_dir: PathBuf, device_name: &str, volume: f32) -> Player {
        let shared = Arc::new(Shared {
            generation: AtomicU64::new(0),
            frames: AtomicU64::new(0),
            paused: AtomicBool::new(true),
            ended: AtomicBool::new(false),
            volume: AtomicU32::new(volume.to_bits()),
        });
        let mut p = Player {
            shared,
            output: None,
            current: None,
            decoder: None,
            tmp_dir,
            device_name: device_name.to_string(),
            last_error: Arc::new(Mutex::new(None)),
        };
        if let Err(e) = p.open_output() {
            log::warn!("no audio output: {e:#}");
            p.set_error(format!("No audio output available: {e}"));
        }
        p
    }

    /// Names of the output devices, for the output picker.
    pub fn devices() -> Vec<String> {
        let host = cpal::default_host();
        let mut names: Vec<String> =
            host.output_devices().map(|it| it.filter_map(|d| d.name().ok()).collect()).unwrap_or_default();
        names.dedup();
        names
    }

    pub fn device_name(&self) -> &str {
        &self.device_name
    }

    pub fn set_device(&mut self, name: &str) {
        let pos = self.position_ms();
        let was_playing = self.is_playing();
        self.stop_decoder();
        self.output = None;
        self.device_name = name.to_string();
        if let Err(e) = self.open_output() {
            self.set_error(format!("Could not open that output: {e}"));
            return;
        }
        if self.current.is_some() {
            self.start_at(pos);
            self.shared.paused.store(!was_playing, Ordering::SeqCst);
        }
    }

    fn open_output(&mut self) -> Result<()> {
        let host = cpal::default_host();
        let device = if self.device_name.is_empty() {
            host.default_output_device()
        } else {
            host.output_devices()?.find(|d| d.name().map(|n| n == self.device_name).unwrap_or(false))
        }
        .or_else(|| host.default_output_device())
        .ok_or_else(|| anyhow!("no output device"))?;

        let supported = device.default_output_config().context("reading the device's format")?;
        let config: cpal::StreamConfig = supported.config();
        let (tx, rx) = bounded::<Chunk>(48);
        let stream = match supported.sample_format() {
            cpal::SampleFormat::F32 => self.build::<f32>(&device, &config, rx)?,
            cpal::SampleFormat::I16 => self.build::<i16>(&device, &config, rx)?,
            cpal::SampleFormat::U16 => self.build::<u16>(&device, &config, rx)?,
            cpal::SampleFormat::I32 => self.build::<i32>(&device, &config, rx)?,
            other => return Err(anyhow!("unsupported sample format {other:?}")),
        };
        stream.play()?;
        self.output = Some(Output { _stream: stream, rate: config.sample_rate.0, channels: config.channels, tx });
        *self.last_error.lock().unwrap() = None;
        Ok(())
    }

    fn build<T>(&self, device: &cpal::Device, config: &cpal::StreamConfig, rx: Receiver<Chunk>) -> Result<cpal::Stream>
    where
        T: SizedSample + FromSample<f32>,
    {
        let shared = self.shared.clone();
        let channels = config.channels as usize;
        let mut buf: Vec<f32> = Vec::new();
        let mut pos = 0usize;
        let mut buf_gen = u64::MAX;
        let errors = self.last_error.clone();
        let stream = device.build_output_stream(
            config,
            move |out: &mut [T], _| {
                let silence = T::from_sample(0.0f32);
                if shared.paused.load(Ordering::Relaxed) {
                    out.fill(silence);
                    return;
                }
                let want = shared.generation.load(Ordering::Relaxed);
                if buf_gen != want {
                    buf.clear();
                    pos = 0;
                    buf_gen = want;
                }
                let vol = f32::from_bits(shared.volume.load(Ordering::Relaxed));
                let mut i = 0;
                while i < out.len() {
                    if pos >= buf.len() {
                        match rx.try_recv() {
                            Ok(c) if c.generation != want => continue,
                            Ok(c) if c.end => {
                                shared.ended.store(true, Ordering::Relaxed);
                                break;
                            }
                            Ok(c) => {
                                buf = c.samples;
                                pos = 0;
                            }
                            Err(_) => break,
                        }
                    }
                    let n = (out.len() - i).min(buf.len() - pos);
                    for k in 0..n {
                        out[i + k] = T::from_sample(buf[pos + k] * vol);
                    }
                    i += n;
                    pos += n;
                }
                out[i..].fill(silence);
                if shared.generation.load(Ordering::Relaxed) == want {
                    shared.frames.fetch_add((i / channels) as u64, Ordering::Relaxed);
                }
            },
            move |e| {
                log::warn!("audio stream error: {e}");
                *errors.lock().unwrap() = Some(format!("Audio output error: {e}"));
            },
            None,
        )?;
        Ok(stream)
    }

    fn set_error(&self, msg: String) {
        *self.last_error.lock().unwrap() = Some(msg);
    }

    pub fn take_error(&self) -> Option<String> {
        self.last_error.lock().unwrap().take()
    }

    /// Load a book, paused, at `position_ms`.
    pub fn load(&mut self, source: Source, position_ms: i64, speed: f32) {
        self.stop_decoder();
        let concat_list = match &source {
            Source::Files(files) => write_concat_list(&self.tmp_dir, files).ok(),
            Source::File(_) => None,
        };
        self.current = Some(Current { source, concat_list, base_ms: position_ms, speed: clamp_speed(speed) });
        self.shared.paused.store(true, Ordering::SeqCst);
        self.start_at(position_ms);
    }

    pub fn unload(&mut self) {
        self.stop_decoder();
        self.current = None;
        self.shared.paused.store(true, Ordering::SeqCst);
    }

    /// The loaded source and its concat list, for working out waveforms off the main thread.
    pub fn source(&self) -> Option<(Source, Option<PathBuf>)> {
        self.current.as_ref().map(|c| (c.source.clone(), c.concat_list.clone()))
    }

    pub fn play(&mut self) {
        if self.current.is_none() {
            return;
        }
        if self.shared.ended.load(Ordering::SeqCst) {
            self.start_at(0);
        }
        if self.decoder.is_none() {
            let pos = self.position_ms();
            self.start_at(pos);
        }
        self.shared.paused.store(false, Ordering::SeqCst);
    }

    pub fn pause(&mut self) {
        self.shared.paused.store(true, Ordering::SeqCst);
    }

    pub fn is_playing(&self) -> bool {
        self.current.is_some() && !self.shared.paused.load(Ordering::SeqCst)
    }

    pub fn ended(&self) -> bool {
        self.shared.ended.load(Ordering::SeqCst)
    }

    pub fn seek(&mut self, position_ms: i64) {
        if self.current.is_some() {
            self.start_at(position_ms.max(0));
        }
    }

    pub fn speed(&self) -> f32 {
        self.current.as_ref().map(|c| c.speed).unwrap_or(1.0)
    }

    pub fn set_speed(&mut self, speed: f32) {
        let pos = self.position_ms();
        if let Some(c) = &mut self.current {
            c.speed = clamp_speed(speed);
            self.start_at(pos);
        }
    }

    pub fn set_volume(&self, v: f32) {
        self.shared.volume.store(v.clamp(0.0, 1.5).to_bits(), Ordering::SeqCst);
    }

    /// Current position in the book, in milliseconds.
    pub fn position_ms(&self) -> i64 {
        let Some(c) = &self.current else { return 0 };
        let Some(o) = &self.output else { return c.base_ms };
        let frames = self.shared.frames.load(Ordering::SeqCst) as f64;
        c.base_ms + (frames / o.rate as f64 * 1000.0 * c.speed as f64) as i64
    }

    fn start_at(&mut self, position_ms: i64) {
        self.stop_decoder();
        let Some(cur) = &mut self.current else { return };
        cur.base_ms = position_ms.max(0);
        let generation = self.shared.generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.shared.frames.store(0, Ordering::SeqCst);
        self.shared.ended.store(false, Ordering::SeqCst);
        let Some(out) = &self.output else { return };

        let mut cmd = crate::util::command("ffmpeg");
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
        if cur.base_ms > 0 {
            cmd.args(["-ss", &format!("{:.3}", cur.base_ms as f64 / 1000.0)]);
        }
        match (&cur.source, &cur.concat_list) {
            (Source::Files(_), Some(list)) => {
                cmd.args(["-f", "concat", "-safe", "0", "-i"]).arg(list);
            }
            (Source::Files(files), None) => {
                cmd.arg("-i").arg(files.first().cloned().unwrap_or_default());
            }
            (Source::File(p), _) => {
                cmd.args(crate::util::input_options(p)).arg("-i").arg(p);
            }
        }
        cmd.args(["-vn", "-sn", "-dn", "-map", "0:a:0"]);
        if let Some(filter) = tempo_filter(cur.speed) {
            cmd.args(["-af", &filter]);
        }
        cmd.args(["-f", "f32le", "-ac", &out.channels.to_string(), "-ar", &out.rate.to_string(), "pipe:1"]);
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                self.set_error(format!("Could not start ffmpeg: {e}"));
                return;
            }
        };
        let mut stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take();
        let tx = out.tx.clone();
        let shared = self.shared.clone();
        let errors = self.last_error.clone();
        let chunk_samples = 4096 * out.channels as usize;
        let handle = thread::spawn(move || {
            let mut bytes = vec![0u8; chunk_samples * 4];
            let mut filled = 0usize;
            loop {
                if shared.generation.load(Ordering::SeqCst) != generation {
                    return;
                }
                match stdout.read(&mut bytes[filled..]) {
                    Ok(0) => break,
                    Ok(n) => filled += n,
                    Err(_) => break,
                }
                if filled < bytes.len() {
                    continue;
                }
                let samples = to_f32(&bytes[..filled]);
                filled = 0;
                if !send(&tx, &shared, generation, Chunk { generation, samples, end: false }) {
                    return;
                }
            }
            let whole = filled - filled % 4;
            if whole > 0 {
                let samples = to_f32(&bytes[..whole]);
                send(&tx, &shared, generation, Chunk { generation, samples, end: false });
            }
            if let Some(mut err) = stderr {
                let mut msg = String::new();
                let _ = err.read_to_string(&mut msg);
                let msg = msg.trim();
                if !msg.is_empty() && shared.generation.load(Ordering::SeqCst) == generation {
                    log::warn!("ffmpeg: {msg}");
                    *errors.lock().unwrap() = Some(format!("Playback problem: {}", msg.lines().last().unwrap_or(msg)));
                }
            }
            send(&tx, &shared, generation, Chunk { generation, samples: Vec::new(), end: true });
        });
        self.decoder = Some((child, handle));
    }

    fn stop_decoder(&mut self) {
        if let Some((mut child, handle)) = self.decoder.take() {
            // A new generation makes the reader thread give up; killing ffmpeg unblocks its read.
            self.shared.generation.fetch_add(1, Ordering::SeqCst);
            let _ = child.kill();
            let _ = child.wait();
            let _ = handle.join();
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop_decoder();
    }
}

fn send(tx: &Sender<Chunk>, shared: &Shared, generation: u64, mut chunk: Chunk) -> bool {
    loop {
        match tx.send_timeout(chunk, Duration::from_millis(100)) {
            Ok(()) => return true,
            Err(crossbeam_channel::SendTimeoutError::Timeout(c)) => {
                if shared.generation.load(Ordering::SeqCst) != generation {
                    return false;
                }
                chunk = c;
            }
            Err(crossbeam_channel::SendTimeoutError::Disconnected(_)) => return false,
        }
    }
}

fn to_f32(bytes: &[u8]) -> Vec<f32> {
    bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()
}

fn clamp_speed(s: f32) -> f32 {
    if s.is_finite() {
        s.clamp(0.5, 3.0)
    } else {
        1.0
    }
}

/// ffmpeg's atempo accepts 0.5–2.0 per instance, so chain two for faster speeds.
pub fn tempo_filter(speed: f32) -> Option<String> {
    let s = clamp_speed(speed);
    if (s - 1.0).abs() < 0.001 {
        None
    } else if s > 2.0 {
        Some(format!("atempo=2.0,atempo={:.4}", s / 2.0))
    } else {
        Some(format!("atempo={s:.4}"))
    }
}

fn write_concat_list(dir: &Path, files: &[PathBuf]) -> Result<PathBuf> {
    let mut text = String::from("ffconcat version 1.0\n");
    for f in files {
        let p = f.to_string_lossy().replace('\'', "'\\''");
        text.push_str(&format!("file '{p}'\n"));
    }
    let name = format!("concat-{:016x}.txt", crate::util::stable_hash(&text));
    let path = dir.join(name);
    std::fs::write(&path, text)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tempo_chains_above_two() {
        assert_eq!(tempo_filter(1.0), None);
        assert_eq!(tempo_filter(1.25).unwrap(), "atempo=1.2500");
        assert_eq!(tempo_filter(2.5).unwrap(), "atempo=2.0,atempo=1.2500");
        assert_eq!(tempo_filter(0.2).unwrap(), "atempo=0.5000");
    }

    #[test]
    fn concat_list_escapes_quotes() {
        let dir = std::env::temp_dir();
        let p = write_concat_list(&dir, &[PathBuf::from("/a/it's.mp3")]).unwrap();
        let text = std::fs::read_to_string(p).unwrap();
        assert!(text.contains("file '/a/it'\\''s.mp3'"));
    }
}
