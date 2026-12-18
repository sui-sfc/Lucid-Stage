//! MP4 書き出し: 決まった fps で 1 フレームずつ描き（コマ落ちなし）、NV12 にしてエンコーダーへ渡す。
//!
//! エンコーダーは Windows 標準の Media Foundation（GPU のハードウェアエンコーダーを自動で使う。Lucid と同じ）、
//! または PATH 上の ffmpeg。音声は曲ファイルをそのまま mux する。

#[cfg(windows)]
mod mf;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Instant;

use renderer::stage::{StageFrame, StageOffscreen};
use tracing::info;

use crate::stage::StageSession;

pub trait Sink {
    fn video(&mut self, nv12: &[u8]) -> Result<(), String>;
    fn finish(self: Box<Self>) -> Result<(), String>;
}

/// 16 bit インターリーブの音声（AAC が受け付ける 44.1k / 48k・1〜2 ch）。
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Pcm16 {
    pub samples: Vec<i16>,
    pub rate: u32,
    pub channels: u32,
}

/// f32 PCM を AAC 向けの 16 bit にする（Lucid の書き出しと同じ変換）。範囲は [start, end) 秒。
#[cfg_attr(not(windows), allow(dead_code))]
pub fn to_pcm16(samples: &[f32], channels: usize, rate: u32, start: f64, end: f64) -> Pcm16 {
    let ch = channels.max(1);
    let frames = samples.len() / ch;
    let s0 = ((start * rate as f64) as usize).min(frames);
    let s1 = ((end * rate as f64) as usize).clamp(s0, frames);
    let samples = &samples[s0 * ch..s1 * ch];
    let frames = s1 - s0;
    let out_ch = ch.min(2);
    let out_rate = if rate == 44_100 || rate == 48_000 {
        rate
    } else if rate.is_multiple_of(44_100) {
        44_100
    } else {
        48_000
    };
    let q = |v: f32| (v.clamp(-1.0, 1.0) * 32767.0).round() as i16;
    let mut out = Vec::new();
    if frames == 0 {
        return Pcm16 {
            samples: out,
            rate: out_rate,
            channels: out_ch as u32,
        };
    }
    if out_rate == rate {
        out.reserve(frames * out_ch);
        for f in 0..frames {
            for c in 0..out_ch {
                out.push(q(samples[f * ch + c]));
            }
        }
    } else {
        let step = rate as f64 / out_rate as f64;
        let n = (frames as f64 / step).floor() as usize;
        let span = step.max(1.0).round() as usize;
        let at = |i: usize, c: usize| samples[i.min(frames - 1) * ch + c];
        for k in 0..n {
            let pos = k as f64 * step;
            let i = pos as usize;
            let frac = (pos - i as f64) as f32;
            for c in 0..out_ch {
                let a: f32 = (0..span).map(|j| at(i + j, c)).sum::<f32>() / span as f32;
                let b: f32 = (0..span).map(|j| at(i + 1 + j, c)).sum::<f32>() / span as f32;
                out.push(q(a + (b - a) * frac));
            }
        }
    }
    Pcm16 {
        samples: out,
        rate: out_rate,
        channels: out_ch as u32,
    }
}

struct FfmpegSink {
    child: Child,
}

impl FfmpegSink {
    fn new(
        out: &Path,
        w: u32,
        h: u32,
        fps: u32,
        audio: Option<(&Path, f64, f64)>,
        bitrate_mbps: u32,
    ) -> Result<Self, String> {
        let mut cmd = Command::new("ffmpeg");
        cmd.args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "nv12",
        ])
        .args(["-s", &format!("{w}x{h}"), "-r", &fps.to_string(), "-i", "-"]);
        if let Some((a, start, dur)) = audio {
            cmd.args([
                "-ss",
                &format!("{start:.3}"),
                "-t",
                &format!("{dur:.3}"),
                "-i",
            ])
            .arg(a);
            cmd.args(["-map", "0:v", "-map", "1:a", "-c:a", "aac", "-b:a", "192k"]);
        }
        cmd.args([
            "-c:v",
            "libx264",
            "-preset",
            "medium",
            "-b:v",
            &format!("{bitrate_mbps}M"),
            "-pix_fmt",
            "yuv420p",
        ])
        .args([
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
            "-colorspace",
            "bt709",
            "-color_range",
            "tv",
        ])
        .args(["-movflags", "+faststart"])
        .arg(out)
        .stdin(Stdio::piped());
        let child = cmd
            .spawn()
            .map_err(|e| format!("ffmpeg を起動できません（PATH に ffmpeg が必要です）: {e}"))?;
        Ok(Self { child })
    }
}

impl Sink for FfmpegSink {
    fn video(&mut self, nv12: &[u8]) -> Result<(), String> {
        self.child
            .stdin
            .as_mut()
            .ok_or("ffmpeg stdin closed")?
            .write_all(nv12)
            .map_err(|e| format!("ffmpeg への書き込みに失敗: {e}"))
    }

    fn finish(mut self: Box<Self>) -> Result<(), String> {
        drop(self.child.stdin.take());
        let st = self.child.wait().map_err(|e| e.to_string())?;
        if st.success() {
            Ok(())
        } else {
            Err(format!("ffmpeg が失敗しました ({st})"))
        }
    }
}

pub struct ExportOptions {
    pub out: PathBuf,
    pub start: f64,
    pub end: f64,
    pub fps: u32,
    pub lyrics: bool,
    /// "auto" | "mf" | "ffmpeg"
    pub encoder: String,
    pub bitrate_mbps: u32,
    /// 指定すると MP4 の代わりに PNG 連番（検証用）
    pub png_dir: Option<PathBuf>,
}

fn open_sink(
    session: &StageSession,
    o: &ExportOptions,
    w: u32,
    h: u32,
) -> Result<Box<dyn Sink>, String> {
    let dur = o.end - o.start;
    let use_mf = cfg!(windows) && o.encoder != "ffmpeg";
    if use_mf {
        #[cfg(windows)]
        {
            let pcm = session
                .audio
                .as_ref()
                .map(|a| to_pcm16(&a.samples, a.channels, a.sample_rate, o.start, o.end));
            return Ok(Box::new(mf::MfSink::new(
                &o.out,
                w,
                h,
                o.fps,
                o.bitrate_mbps * 1_000_000,
                pcm,
            )?));
        }
    }
    if o.encoder == "mf" && !cfg!(windows) {
        return Err(
            "Media Foundation は Windows でのみ使えます（--encoder ffmpeg を指定してください）"
                .into(),
        );
    }
    let audio = session.audio_path.as_deref().map(|p| (p, o.start, dur));
    Ok(Box::new(FfmpegSink::new(
        &o.out,
        w,
        h,
        o.fps,
        audio,
        o.bitrate_mbps,
    )?))
}

/// 書き出しを実行する。`progress(done, total)` は毎フレーム呼ばれる。
pub fn export(
    session: &mut StageSession,
    off: &mut StageOffscreen,
    o: &ExportOptions,
    mut progress: impl FnMut(u64, u64),
) -> Result<(), String> {
    let (w, h) = off.size();
    let total = (((o.end - o.start) * o.fps as f64).round() as u64).max(1);
    if let Some(parent) = o.out.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut sink = match &o.png_dir {
        Some(d) => {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            None
        }
        None => Some(open_sink(session, o, w, h)?),
    };
    // 物理を落ち着かせるため、開始の 2 秒前から姿勢だけ進めておく
    let mut t = (o.start - 2.0).max(0.0);
    while t < o.start {
        let _ = session.frame(t, false, &mut off.renderer, &off.device, &off.queue);
        t += 1.0 / 30.0;
    }
    let started = Instant::now();
    for i in 0..total {
        let t = o.start + i as f64 / o.fps as f64;
        let (device, queue) = (off.device.clone(), off.queue.clone());
        let fd = session.frame(t, o.lyrics, &mut off.renderer, &device, &queue);
        let frame = StageFrame {
            camera: &fd.camera,
            time: t as f32,
            look: fd.look,
            model: fd.pose,
            safe_rect: fd.safe_rect,
            lyrics: &fd.lyrics,
        };
        match (&mut sink, &o.png_dir) {
            (Some(s), _) => s.video(&off.render_nv12(&frame).map_err(|e| e.to_string())?)?,
            (None, Some(d)) => {
                let rgba = off.render_rgba(&frame).map_err(|e| e.to_string())?;
                image::RgbaImage::from_raw(w, h, rgba)
                    .ok_or("bad frame")?
                    .save(renderer::frame_png_path(d, i))
                    .map_err(|e| e.to_string())?;
            }
            _ => unreachable!(),
        }
        progress(i + 1, total);
    }
    if let Some(s) = sink {
        s.finish()?;
    }
    let secs = started.elapsed().as_secs_f64();
    info!(frames = total, fps = format!("{:.1}", total as f64 / secs.max(1e-3)), out = %o.out.display(), "書き出し完了");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcm16_trims_and_resamples() {
        let samples = vec![0.5f32; 96_000 * 2 * 2];
        let p = to_pcm16(&samples, 2, 96_000, 0.5, 1.5);
        assert_eq!(p.rate, 48_000);
        assert_eq!(p.channels, 2);
        assert_eq!(p.samples.len(), 48_000 * 2);
        let p = to_pcm16(&samples, 2, 96_000, 3.0, 4.0);
        assert!(p.samples.is_empty());
    }
}
