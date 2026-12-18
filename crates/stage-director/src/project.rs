//! プロジェクトファイル（TOML）。素材はユーザーが持ち込み、パスはプロジェクトファイルからの相対で書ける。

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LyricsMode {
    #[default]
    On,
    Off,
    /// オン版とオフ版を両方書き出す
    Both,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Song {
    pub audio: Option<PathBuf>,
    pub lrc: Option<PathBuf>,
    /// モーションの 0 フレームを曲の何秒に合わせるか
    pub offset: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Model {
    pub pmx: Option<PathBuf>,
    /// ボーン・表情・リップのモーション（後に書いたものが同名トラックを上書き）
    pub motion: Vec<PathBuf>,
    /// 髪・スカートの簡易物理
    pub physics: bool,
}

impl Default for Model {
    fn default() -> Self {
        Self {
            pmx: None,
            motion: Vec::new(),
            physics: true,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Camera {
    pub vmd: Option<PathBuf>,
    /// true なら曲解析からカメラを自動生成する（vmd より優先）
    pub auto: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub theme: String,
    pub background_max: f32,
    pub model_brightness: f32,
    pub bloom: f32,
    pub reflection: f32,
    pub shadow: f32,
    pub city_seed: u64,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            theme: "cyber".into(),
            background_max: 0.75,
            model_brightness: 1.0,
            bloom: 0.6,
            reflection: 0.28,
            shadow: 0.45,
            city_seed: 7,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Lyrics {
    pub mode: LyricsMode,
    pub font: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Export {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// 書き出す範囲（秒）。省略時は曲（またはモーション）の全体
    pub start: f64,
    pub end: Option<f64>,
    pub out: PathBuf,
    /// "auto" | "mf" | "ffmpeg"
    pub encoder: String,
    pub bitrate_mbps: u32,
}

impl Default for Export {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            fps: 30,
            start: 0.0,
            end: None,
            out: PathBuf::from("output/stage.mp4"),
            encoder: "auto".into(),
            bitrate_mbps: 16,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Project {
    pub song: Song,
    pub model: Model,
    pub camera: Camera,
    pub look: Look,
    pub lyrics: Lyrics,
    pub export: Export,
    /// プロジェクトファイルのあるフォルダ（読み込み時に設定）
    #[serde(skip)]
    pub base_dir: PathBuf,
}

impl Project {
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("プロジェクトを読めません: {}", path.display()))?;
        let mut p: Project = toml::from_str(&text)
            .with_context(|| format!("プロジェクトの書式が不正です: {}", path.display()))?;
        p.base_dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        Ok(p)
    }

    /// プロジェクトからの相対パスを解決する。
    pub fn resolve(&self, p: &Path) -> PathBuf {
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            self.base_dir.join(p)
        }
    }

    /// 解析結果のキャッシュ置き場（プロジェクトの隣）。
    pub fn cache_dir(&self) -> PathBuf {
        self.base_dir.join(".lucid-stage-cache")
    }

    /// 雛形（`lucid-stage new-project` 用）。
    pub fn template() -> &'static str {
        include_str!("../project_template.toml")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_parses_with_defaults() {
        let p: Project = toml::from_str(Project::template()).unwrap();
        assert_eq!(p.export.fps, 30);
        assert_eq!(p.lyrics.mode, LyricsMode::Both);
        assert!(p.model.physics);
        let empty: Project = toml::from_str("").unwrap();
        assert_eq!(empty.export.width, 1920);
    }
}
