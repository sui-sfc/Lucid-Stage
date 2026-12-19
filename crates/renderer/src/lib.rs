//! Rendering Engine: Lucid 本体の都市 (`lucid-city`) を背景に、高台・PMX モデル（またはシルエット）・
//! 字幕歌詞を重ねる。P0 検証シーン、PNG 連番キャプチャ、MP4 書き出しも担う。
//!
//! VMD バイナリ構造には依存せず、`camera-engine` の `EvaluatedCamera` と
//! lucid-core の `VisualScore`（`show::CityShow` 経由）のみを受け取る。

pub mod capture;
pub mod city_renderer;
pub mod export;
pub mod export_ffmpeg;
#[cfg(windows)]
pub mod export_mf;
pub mod geometry;
pub mod lyric_wall;
pub mod pmx_model;
pub mod scene;
pub mod show;
pub mod silhouette;
pub mod sparkle;
pub mod theme;

use std::path::PathBuf;
use thiserror::Error;

pub use capture::{OFFSCREEN_COLOR_FORMAT, OffscreenPngRenderer, frame_png_path};
pub use city_renderer::{STAGE_DEPTH_FORMAT, StageFrame, StageRenderer};
pub use export::{
    LyricsExportMode, Mp4Backend, Mp4ExportConfig, Pcm16Audio, VideoSink, dual_lyrics_mp4_paths,
    open_mp4_sink, rgba8_to_nv12_bt709,
};
pub use geometry::{
    DebugSceneGeometry, REFERENCE_POINTS_MMD, SceneVertex, build_target_marker_lines,
};
pub use lyric_wall::ActiveLyric;
pub use pmx_model::{LIGHT_DIR, ModelGpu, ModelLook, ModelPose};
pub use scene::{CLEAR_COLOR, DEPTH_FORMAT, SceneRenderer};
pub use show::{CityShow, ShowFrame, camera_score, stage_frame};
pub use silhouette::{CityVertex, build_plateau};
pub use theme::{SceneMode, StageRenderOptions};

/// レンダリング・PNG 保存・MP4 書き出しエラー。
#[derive(Debug, Error)]
pub enum RendererError {
    #[error("GPU initialization failed: {0}")]
    GpuInit(String),

    #[error("GPU framebuffer readback failed: {0}")]
    Readback(String),

    #[error("failed to save PNG to '{path}': {reason}")]
    PngSave { path: PathBuf, reason: String },

    #[error("MP4 export failed: {0}")]
    Mp4Export(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn validate_wgsl(name: &str, src: &str) {
        let module = naga::front::wgsl::parse_str(src)
            .unwrap_or_else(|e| panic!("{name} parse failed: {e}"));
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        );
        validator
            .validate(&module)
            .unwrap_or_else(|e| panic!("{name} validation failed: {e}"));
    }

    #[test]
    fn all_wgsl_shaders_validate_with_naga() {
        validate_wgsl("scene.wgsl", include_str!("shaders/scene.wgsl"));
        validate_wgsl("bloom.wgsl", include_str!("shaders/bloom.wgsl"));
        validate_wgsl("stage_post.wgsl", include_str!("shaders/stage_post.wgsl"));
        validate_wgsl("silhouette.wgsl", include_str!("shaders/silhouette.wgsl"));
        validate_wgsl("lyric_wall.wgsl", include_str!("shaders/lyric_wall.wgsl"));
        validate_wgsl("nv12.wgsl", include_str!("shaders/nv12.wgsl"));
        validate_wgsl("pmx_model.wgsl", include_str!("shaders/pmx_model.wgsl"));
        validate_wgsl("sparkle.wgsl", include_str!("shaders/sparkle.wgsl"));
    }

    #[test]
    fn verification_and_stage_geometries_are_valid() {
        let debug_geom = DebugSceneGeometry::build_verification_scene();
        assert_eq!(debug_geom.solid_vertices.len() % 3, 0);
        assert_eq!(debug_geom.line_vertices.len() % 2, 0);

        let sil = silhouette::build_performer_silhouette();
        assert!(!sil.is_empty());
        assert_eq!(sil.len() % 3, 0);
        let plateau = build_plateau();
        assert!(!plateau.is_empty());
        assert_eq!(plateau.len() % 3, 0);
    }

    #[test]
    fn nv12_bt709_conversion_and_dual_paths() {
        // 灰色 RGBA (128, 128, 128, 255) -> NV12 の UV は 128 に近い無彩色になる
        let rgba = vec![128u8, 128, 128, 255].repeat(4 * 2);
        let mut nv12 = Vec::new();
        rgba8_to_nv12_bt709(&rgba, 4, 2, &mut nv12);
        assert_eq!(nv12.len(), 4 * 2 + 4);
        assert!((i16::from(nv12[0]) - 126).abs() <= 2);
        assert_eq!(nv12[8], 128);
        assert_eq!(nv12[9], 128);

        let (on, off) = dual_lyrics_mp4_paths(std::path::Path::new("out/hand_in_hand.mp4"));
        assert_eq!(on, PathBuf::from("out/hand_in_hand_lyrics_on.mp4"));
        assert_eq!(off, PathBuf::from("out/hand_in_hand_lyrics_off.mp4"));
    }

    #[test]
    fn frame_png_naming_matches_spec() {
        let p = frame_png_path(std::path::Path::new("out"), 42);
        assert_eq!(p, PathBuf::from("out/frame_000042.png"));
    }
}
