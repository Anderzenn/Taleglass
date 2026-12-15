//! Reading tags, chapters and cover art with ffprobe / ffmpeg.

use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;

use super::db::Chapter;

#[derive(Debug, Default, Clone)]
pub struct Probe {
    pub duration_ms: i64,
    pub tags: HashMap<String, String>,
    pub chapters: Vec<Chapter>,
    pub has_picture: bool,
    pub codec: String,
}

impl Probe {
    pub fn tag(&self, keys: &[&str]) -> String {
        for k in keys {
            if let Some(v) = self.tags.get(*k) {
                let v = v.trim();
                if !v.is_empty() {
                    return v.to_string();
                }
            }
        }
        String::new()
    }
}

pub fn ffmpeg_available() -> bool {
    let ok = |bin: &str| {
        crate::util::command(bin)
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    };
    ok("ffmpeg") && ok("ffprobe")
}

pub fn probe(path: &Path) -> Result<Probe> {
    let out = crate::util::command("ffprobe")
        .args(["-v", "quiet", "-print_format", "json", "-show_format", "-show_streams", "-show_chapters"])
        .args(crate::util::input_options(path))
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .context("could not run ffprobe")?;
    if !out.status.success() {
        bail!("ffprobe could not read {}", path.display());
    }
    let v: Value = serde_json::from_slice(&out.stdout)?;
    let mut p = Probe::default();

    let secs = |x: &Value| -> f64 {
        match x {
            Value::String(s) => s.parse().unwrap_or(0.0),
            Value::Number(n) => n.as_f64().unwrap_or(0.0),
            _ => 0.0,
        }
    };
    p.duration_ms = (secs(&v["format"]["duration"]) * 1000.0) as i64;

    let mut add_tags = |obj: &Value| {
        if let Some(map) = obj.as_object() {
            for (k, val) in map {
                if let Some(s) = val.as_str() {
                    p.tags.entry(k.to_lowercase()).or_insert_with(|| s.to_string());
                }
            }
        }
    };
    add_tags(&v["format"]["tags"]);
    if let Some(streams) = v["streams"].as_array() {
        for s in streams {
            match s["codec_type"].as_str() {
                Some("audio") if p.codec.is_empty() => {
                    p.codec = s["codec_name"].as_str().unwrap_or("").to_string();
                    add_tags(&s["tags"]);
                    if p.duration_ms == 0 {
                        p.duration_ms = (secs(&s["duration"]) * 1000.0) as i64;
                    }
                }
                Some("video")
                    if (s["disposition"]["attached_pic"].as_i64() == Some(1)
                        || s["codec_name"] == "mjpeg"
                        || s["codec_name"] == "png") =>
                {
                    p.has_picture = true;
                }
                _ => {}
            }
        }
    }
    if let Some(chs) = v["chapters"].as_array() {
        for (i, c) in chs.iter().enumerate() {
            let start = (secs(&c["start_time"]) * 1000.0) as i64;
            let end = (secs(&c["end_time"]) * 1000.0) as i64;
            let title = c["tags"]["title"].as_str().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            p.chapters.push(Chapter {
                title: title.unwrap_or_else(|| format!("Chapter {}", i + 1)),
                start_ms: start,
                length_ms: (end - start).max(0),
                file: None,
            });
        }
    }
    Ok(p)
}

/// Save the embedded cover picture as a JPEG. Returns false when the file has none.
pub fn extract_cover(path: &Path, out: &Path) -> bool {
    let status = crate::util::command("ffmpeg")
        .args(["-v", "error", "-y"])
        .args(crate::util::input_options(path))
        .arg("-i")
        .arg(path)
        .args(["-an", "-map", "0:v:0", "-frames:v", "1", "-vf", "scale='min(800,iw)':-2", "-q:v", "3"])
        .arg(out)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    matches!(status, Ok(s) if s.success()) && out.exists()
}
