//! Optional video metadata & bounded frame extraction via `ffprobe`/`ffmpeg`.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::Deserialize;
use tokio::process::Command;

const VIDEO_TIMEOUT: Duration = Duration::from_secs(45);

#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SamplingStrategy {
    Uniform,
    Scene,
    Timestamps(Vec<u64>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct VideoMetadata {
    pub duration_secs: f64,
    pub width: u32,
    pub height: u32,
    pub codec: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExtractedFrames {
    pub metadata: VideoMetadata,
    pub frame_paths: Vec<PathBuf>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct FfmpegVideo {
    ffprobe_cmd: String,
    ffmpeg_cmd: String,
}

impl Default for FfmpegVideo {
    fn default() -> Self {
        Self {
            ffprobe_cmd: "ffprobe".to_owned(),
            ffmpeg_cmd: "ffmpeg".to_owned(),
        }
    }
}

impl FfmpegVideo {
    #[cfg(test)]
    pub fn with_commands(ffprobe_cmd: impl Into<String>, ffmpeg_cmd: impl Into<String>) -> Self {
        Self {
            ffprobe_cmd: ffprobe_cmd.into(),
            ffmpeg_cmd: ffmpeg_cmd.into(),
        }
    }

    pub async fn probe(&self, path: &Path, size_bytes: u64) -> Result<VideoMetadata, String> {
        let mut cmd = Command::new(&self.ffprobe_cmd);
        cmd.args([
            "-v",
            "quiet",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

        let output = tokio::time::timeout(Duration::from_secs(15), cmd.output())
            .await
            .map_err(|_| "ffprobe timed out".to_owned())?
            .map_err(|e| format!("could not run `{}`: {e}", self.ffprobe_cmd))?;

        if !output.status.success() {
            return Err("ffprobe failed to inspect video".to_owned());
        }
        parse_ffprobe_json(&String::from_utf8_lossy(&output.stdout), size_bytes)
    }

    pub async fn extract_frames(
        &self,
        video_path: &Path,
        out_dir: &Path,
        size_bytes: u64,
        max_frames: usize,
        strategy: SamplingStrategy,
    ) -> Result<ExtractedFrames, String> {
        let metadata = self.probe(video_path, size_bytes).await?;
        let cap = max_frames.max(1);
        std::fs::create_dir_all(out_dir).map_err(|e| format!("could not create frame dir: {e}"))?;

        let pattern = out_dir.join("frame_%03d.jpg");
        let mut cmd = Command::new(&self.ffmpeg_cmd);
        cmd.arg("-y").arg("-i").arg(video_path);

        match strategy {
            SamplingStrategy::Uniform => {
                let interval = (metadata.duration_secs / cap as f64).max(1.0);
                cmd.arg("-vf")
                    .arg(format!("fps=1/{interval:.2}"))
                    .arg("-frames:v")
                    .arg(cap.to_string());
            }
            SamplingStrategy::Scene => {
                cmd.arg("-vf")
                    .arg("select='gt(scene,0.3)'")
                    .arg("-vsync")
                    .arg("vfr")
                    .arg("-frames:v")
                    .arg(cap.to_string());
            }
            SamplingStrategy::Timestamps(stamps) => {
                if let Some(first) = stamps.first() {
                    cmd.arg("-ss").arg(first.to_string());
                }
                cmd.arg("-frames:v")
                    .arg(cap.min(stamps.len().max(1)).to_string());
            }
        }

        cmd.arg(&pattern)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let output = tokio::time::timeout(VIDEO_TIMEOUT, cmd.output())
            .await
            .map_err(|_| "ffmpeg timed out".to_owned())?
            .map_err(|e| format!("could not run `{}`: {e}", self.ffmpeg_cmd))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            return Err(format!("ffmpeg failed: {stderr}"));
        }

        let mut frame_paths: Vec<PathBuf> = std::fs::read_dir(out_dir)
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|p| p.is_file())
            .collect();
        frame_paths.sort();
        frame_paths.truncate(cap);

        let mut warnings = vec![
            "Frames are sampled stills; they do not capture full motion or audio in the video."
                .to_owned(),
        ];
        if frame_paths.is_empty() {
            warnings.push("No frames were extracted from this video.".to_owned());
        }

        Ok(ExtractedFrames {
            metadata,
            frame_paths,
            warnings,
        })
    }
}

#[derive(Deserialize)]
struct ProbeJson {
    #[serde(default)]
    format: ProbeFormat,
    #[serde(default)]
    streams: Vec<ProbeStream>,
}

#[derive(Default, Deserialize)]
struct ProbeFormat {
    #[serde(default)]
    duration: Option<String>,
}

#[derive(Deserialize)]
struct ProbeStream {
    #[serde(default)]
    codec_type: String,
    #[serde(default)]
    codec_name: String,
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
}

fn parse_ffprobe_json(raw: &str, size_bytes: u64) -> Result<VideoMetadata, String> {
    let parsed: ProbeJson =
        serde_json::from_str(raw).map_err(|e| format!("invalid ffprobe JSON: {e}"))?;
    let duration_secs = parsed
        .format
        .duration
        .as_deref()
        .and_then(|d| d.parse::<f64>().ok())
        .unwrap_or(0.0);
    let video = parsed.streams.into_iter().find(|s| s.codec_type == "video");
    let (width, height, codec) = match video {
        Some(v) => (v.width, v.height, v.codec_name),
        None => (0, 0, "unknown".to_owned()),
    };
    Ok(VideoMetadata {
        duration_secs,
        width,
        height,
        codec,
        size_bytes,
    })
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[tokio::test]
    async fn probes_metadata_and_caps_extracted_frames() {
        let dir = tempfile::tempdir().unwrap();
        let probe = script(
            dir.path(),
            "ffprobe",
            r#"echo '{"format":{"duration":"120.5"},"streams":[{"codec_type":"video","codec_name":"h264","width":1920,"height":1080}]}'"#,
        );
        let out_dir = dir.path().join("frames");
        let ffmpeg = script(
            dir.path(),
            "ffmpeg",
            &format!(
                "mkdir -p '{d}'\ntouch '{d}/frame_001.jpg' '{d}/frame_002.jpg' '{d}/frame_003.jpg'",
                d = out_dir.display()
            ),
        );
        let video = dir.path().join("clip.mp4");
        std::fs::write(&video, b"fake").unwrap();

        let adapter =
            FfmpegVideo::with_commands(probe.display().to_string(), ffmpeg.display().to_string());
        let extracted = adapter
            .extract_frames(&video, &out_dir, 1024, 2, SamplingStrategy::Uniform)
            .await
            .unwrap();

        assert_eq!(extracted.metadata.width, 1920);
        assert_eq!(extracted.metadata.codec, "h264");
        assert_eq!(extracted.frame_paths.len(), 2);
    }
}
