//! Chapter waveform for the Now Playing screen.

use std::io::Read;
use std::process::{Command, Stdio};

use super::Source;

/// Loudness of `bars` evenly spaced slices of [start_ms, start_ms + len_ms), scaled to 0..1.
pub fn chapter_wave(
    source: &Source,
    concat_list: Option<&std::path::Path>,
    start_ms: i64,
    len_ms: i64,
    bars: usize,
) -> Option<Vec<f32>> {
    if len_ms <= 0 || bars == 0 {
        return None;
    }
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
    cmd.args(["-ss", &format!("{:.3}", start_ms as f64 / 1000.0)]);
    match (source, concat_list) {
        (Source::Files(_), Some(list)) => {
            cmd.args(["-f", "concat", "-safe", "0", "-i"]).arg(list);
        }
        (Source::Files(f), None) => {
            cmd.arg("-i").arg(f.first()?);
        }
        (Source::File(p), _) => {
            cmd.arg("-i").arg(p);
        }
    }
    cmd.args(["-t", &format!("{:.3}", len_ms as f64 / 1000.0)]);
    cmd.args(["-vn", "-map", "0:a:0", "-ac", "1", "-ar", "400", "-f", "s16le", "pipe:1"]);
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut raw = Vec::new();
    child.stdout.take()?.read_to_end(&mut raw).ok()?;
    let _ = child.wait();

    let samples: Vec<f32> = raw.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
    if samples.is_empty() {
        return None;
    }
    Some(bucket(&samples, bars))
}

fn bucket(samples: &[f32], bars: usize) -> Vec<f32> {
    let per = (samples.len() as f64 / bars as f64).max(1.0);
    let mut out: Vec<f32> = (0..bars)
        .map(|i| {
            let a = (i as f64 * per) as usize;
            let b = (((i + 1) as f64 * per) as usize).min(samples.len());
            if a >= b {
                return 0.0;
            }
            let sum: f32 = samples[a..b].iter().map(|s| s * s).sum();
            (sum / (b - a) as f32).sqrt()
        })
        .collect();
    let max = out.iter().cloned().fold(0.0f32, f32::max);
    if max > 0.0 {
        for v in &mut out {
            // A gentle curve so quiet passages still show.
            *v = (*v / max).powf(0.7);
        }
    }
    out
}

/// Placeholder bars shown while the real waveform is being worked out.
pub fn flat(bars: usize) -> Vec<f32> {
    vec![0.08; bars]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets_are_normalised() {
        let s: Vec<f32> = (0..1000).map(|i| if i < 500 { 0.1 } else { 0.5 }).collect();
        let b = bucket(&s, 10);
        assert_eq!(b.len(), 10);
        assert!((b[9] - 1.0).abs() < 1e-5);
        assert!(b[0] < b[9]);
    }
}
