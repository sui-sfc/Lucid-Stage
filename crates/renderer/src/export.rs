//! MP4 書き出し抽象化（Windows ネイティブ Media Foundation / FFmpeg フォールバック / 歌詞 ON・OFF 一括出力）。

use std::fs;
use std::path::{Path, PathBuf};

use crate::RendererError;
use crate::export_ffmpeg::FfmpegSink;

#[cfg(windows)]
use crate::export_mf::MediaFoundationSink;

/// MP4 書き出し時の歌詞モード。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LyricsExportMode {
    #[default]
    On,
    Off,
    /// 歌詞オン版・オフ版の 2 本を連続で一括書き出しする（仕様書 4 節）。
    Both,
}

impl LyricsExportMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "on" | "true" | "yes" | "1" => Some(Self::On),
            "off" | "false" | "no" | "0" => Some(Self::Off),
            "both" | "all" => Some(Self::Both),
            _ => None,
        }
    }
}

/// MP4 エンコーダーバックエンド選択。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mp4Backend {
    /// Windows では Media Foundation、それ以外では FFmpeg を使う。
    #[default]
    Auto,
    Ffmpeg,
    #[cfg(windows)]
    MediaFoundation,
}

/// Media Foundation AAC エンコード用のインターリーブ 16-bit PCM 音声。
#[derive(Debug, Clone)]
pub struct Pcm16Audio {
    pub sample_rate: u32,
    pub channels: u16,
    pub samples: Vec<i16>,
}

/// MP4 出力設定（既定 1920×1080 / 30fps、4K/60fps もオプション指定可）。
#[derive(Debug, Clone)]
pub struct Mp4ExportConfig {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate: u32,
    pub backend: Mp4Backend,
    pub audio_path: Option<PathBuf>,
    pub pcm_audio: Option<Pcm16Audio>,
}

impl Default for Mp4ExportConfig {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            fps: 30,
            bitrate: 16_000_000,
            backend: Mp4Backend::Auto,
            audio_path: None,
            pcm_audio: None,
        }
    }
}

/// 1 フレームずつ RGBA8 を受け取って MP4 を書き出す共通シンク。
pub trait VideoSink {
    fn write_rgba_frame(&mut self, rgba: &[u8]) -> Result<(), RendererError>;
    fn finish(self: Box<Self>) -> Result<(), RendererError>;
}

/// 設定に応じた MP4 シンクを開く。
pub fn open_mp4_sink(out: &Path, config: &Mp4ExportConfig) -> Result<Box<dyn VideoSink>, RendererError> {
    if config.width == 0 || config.height == 0 || config.width % 2 != 0 || config.height % 2 != 0 {
        return Err(RendererError::Mp4Export(format!(
            "MP4 dimensions must be non-zero even numbers (got {}x{})",
            config.width, config.height
        )));
    }
    if let Some(parent) = out.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| {
            RendererError::Mp4Export(format!(
                "failed to create output directory '{}': {e}",
                parent.display()
            ))
        })?;
    }

    match config.backend {
        Mp4Backend::Ffmpeg => Ok(Box::new(FfmpegSink::new(
            out,
            config.width,
            config.height,
            config.fps.max(1),
            config.audio_path.as_deref(),
        )?)),
        #[cfg(windows)]
        Mp4Backend::Auto | Mp4Backend::MediaFoundation => Ok(Box::new(MediaFoundationSink::new(
            out,
            config.width,
            config.height,
            config.fps.max(1),
            config.bitrate,
            config.pcm_audio.clone(),
        )?)),
        #[cfg(not(windows))]
        Mp4Backend::Auto => Ok(Box::new(FfmpegSink::new(
            out,
            config.width,
            config.height,
            config.fps.max(1),
            config.audio_path.as_deref(),
        )?)),
    }
}

/// 歌詞 ON / OFF 一括書き出し時の出力ファイル名ペアを生成する。
/// 例: `stage.mp4` -> `("stage_lyrics_on.mp4", "stage_lyrics_off.mp4")`
pub fn dual_lyrics_mp4_paths(base_out: &Path) -> (PathBuf, PathBuf) {
    let stem = base_out
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "output".to_string());
    let ext = base_out
        .extension()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "mp4".to_string());
    let parent = base_out.parent().unwrap_or_else(|| Path::new(""));
    (
        parent.join(format!("{stem}_lyrics_on.{ext}")),
        parent.join(format!("{stem}_lyrics_off.{ext}")),
    )
}

/// sRGB RGBA8 画像を BT.709 リミテッドレンジ NV12 バイト列へ変換する。
pub fn rgba8_to_nv12_bt709(rgba: &[u8], width: usize, height: usize, out: &mut Vec<u8>) {
    let y_len = width * height;
    let uv_len = width * (height / 2);
    out.resize(y_len + uv_len, 0);

    let (y_plane, uv_plane) = out.split_at_mut(y_len);

    for py in 0..height {
        let row_rgba = &rgba[py * width * 4..(py + 1) * width * 4];
        let row_y = &mut y_plane[py * width..(py + 1) * width];
        for px in 0..width {
            let r = f32::from(row_rgba[px * 4]) / 255.0;
            let g = f32::from(row_rgba[px * 4 + 1]) / 255.0;
            let b = f32::from(row_rgba[px * 4 + 2]) / 255.0;
            let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            row_y[px] = (16.0 + 219.0 * y).round().clamp(0.0, 255.0) as u8;
        }
    }

    for by in 0..(height / 2) {
        let r0 = &rgba[(by * 2) * width * 4..(by * 2 + 1) * width * 4];
        let r1 = &rgba[(by * 2 + 1) * width * 4..(by * 2 + 2) * width * 4];
        let uv_row = &mut uv_plane[by * width..(by + 1) * width];
        for bx in 0..(width / 2) {
            let p0 = bx * 8;
            let p1 = p0 + 4;
            let r = (f32::from(r0[p0]) + f32::from(r0[p1]) + f32::from(r1[p0]) + f32::from(r1[p1]))
                / (4.0 * 255.0);
            let g = (f32::from(r0[p0 + 1])
                + f32::from(r0[p1 + 1])
                + f32::from(r1[p0 + 1])
                + f32::from(r1[p1 + 1]))
                / (4.0 * 255.0);
            let b = (f32::from(r0[p0 + 2])
                + f32::from(r0[p1 + 2])
                + f32::from(r1[p0 + 2])
                + f32::from(r1[p1 + 2]))
                / (4.0 * 255.0);
            let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            let cb = 128.0 + 224.0 * (b - y) / (2.0 * (1.0 - 0.0722));
            let cr = 128.0 + 224.0 * (r - y) / (2.0 * (1.0 - 0.2126));
            uv_row[bx * 2] = cb.round().clamp(0.0, 255.0) as u8;
            uv_row[bx * 2 + 1] = cr.round().clamp(0.0, 255.0) as u8;
        }
    }
}
