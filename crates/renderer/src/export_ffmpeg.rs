//! クロスプラットフォーム FFmpeg パイプによる MP4 (H.264 + 任意音声 mux) エンコーダー。

use std::io::Write;
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};

use crate::RendererError;
use crate::export::VideoSink;

pub struct FfmpegSink {
    child: Child,
    stdin: Option<ChildStdin>,
}

impl FfmpegSink {
    pub fn new(
        out: &Path,
        width: u32,
        height: u32,
        fps: u32,
        audio_path: Option<&Path>,
    ) -> Result<Self, RendererError> {
        let mut cmd = Command::new("ffmpeg");
        cmd.arg("-y")
            .arg("-loglevel")
            .arg("error")
            .arg("-f")
            .arg("rawvideo")
            .arg("-pixel_format")
            .arg("rgba")
            .arg("-video_size")
            .arg(format!("{width}x{height}"))
            .arg("-framerate")
            .arg(fps.to_string())
            .arg("-i")
            .arg("-");

        if let Some(audio) = audio_path {
            cmd.arg("-i").arg(audio);
            cmd.arg("-map").arg("0:v:0").arg("-map").arg("1:a:0");
            // MP3 / M4A / AAC はそのままストリームコピーで mux、WAV/FLAC 等は AAC へ変換
            let can_copy = audio
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| {
                    matches!(
                        e.to_ascii_lowercase().as_str(),
                        "mp3" | "m4a" | "aac" | "mp4"
                    )
                })
                .unwrap_or(false);
            if can_copy {
                cmd.arg("-c:a").arg("copy");
            } else {
                cmd.arg("-c:a").arg("aac").arg("-b:a").arg("192k");
            }
            cmd.arg("-shortest");
        }

        cmd.arg("-c:v")
            .arg("libx264")
            .arg("-pix_fmt")
            .arg("yuv420p")
            .arg("-preset")
            .arg("medium")
            .arg("-crf")
            .arg("18")
            .arg("-movflags")
            .arg("+faststart")
            .arg(out)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());

        let mut child = cmd.spawn().map_err(|e| {
            RendererError::Mp4Export(format!(
                "failed to spawn ffmpeg (install ffmpeg or use native Media Foundation on Windows): {e}"
            ))
        })?;
        let stdin = child.stdin.take().ok_or_else(|| {
            RendererError::Mp4Export("failed to open ffmpeg stdin pipe".to_string())
        })?;

        Ok(Self {
            child,
            stdin: Some(stdin),
        })
    }
}

impl VideoSink for FfmpegSink {
    fn write_rgba_frame(&mut self, rgba: &[u8]) -> Result<(), RendererError> {
        let stdin = self.stdin.as_mut().ok_or_else(|| {
            RendererError::Mp4Export("ffmpeg stdin already closed".to_string())
        })?;
        stdin
            .write_all(rgba)
            .map_err(|e| RendererError::Mp4Export(format!("failed writing frame to ffmpeg: {e}")))
    }

    fn finish(mut self: Box<Self>) -> Result<(), RendererError> {
        drop(self.stdin.take());
        let output = self
            .child
            .wait_with_output()
            .map_err(|e| RendererError::Mp4Export(format!("failed waiting for ffmpeg: {e}")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(RendererError::Mp4Export(format!(
                "ffmpeg exited with {}: {}",
                output.status,
                stderr.trim()
            )));
        }
        Ok(())
    }
}
