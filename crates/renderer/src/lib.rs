//! Rendering Engine: SCAN CITY 3D 都市背景、ビル側面歌詞、シルエットプレビュー、
//! P0 検証シーン、PNG 連番キャプチャ、および MP4 書き出し。
//!
//! VMD バイナリ構造には一切依存せず、`camera-engine` の `EvaluatedCamera` と
//! `stage-score` の `StageCue` のみを受け取る。

pub mod capture;
pub mod city_geometry;
pub mod city_renderer;
pub mod export;
pub mod export_ffmpeg;
#[cfg(windows)]
pub mod export_mf;
pub mod geometry;
pub mod lyric_wall;
pub mod scene;
pub mod stage;
pub mod silhouette;
pub mod theme;

use std::path::PathBuf;
use thiserror::Error;

pub use capture::{OFFSCREEN_COLOR_FORMAT, OffscreenPngRenderer, frame_png_path};
pub use city_geometry::{
    CityPoint, CitySeg, CityVertex, LyricFacade, ScanCityGeometry, select_lyric_facade,
};
pub use city_renderer::StageRenderer;
pub use export::{
    LyricsExportMode, Mp4Backend, Mp4ExportConfig, Pcm16Audio, VideoSink, dual_lyrics_mp4_paths,
    open_mp4_sink, rgba8_to_nv12_bt709,
};
pub use geometry::{
    DebugSceneGeometry, REFERENCE_POINTS_MMD, SceneVertex, build_target_marker_lines,
};
pub use scene::{CLEAR_COLOR, DEPTH_FORMAT, SceneRenderer};
pub use theme::{SceneMode, StageRenderOptions, StageTheme};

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
    use camera_engine::{CameraEngine, CoordinateConverter, project_world_to_screen};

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
    fn stage_shaders_validate_with_naga() {
        let common = include_str!("shaders/stage/common.wgsl");
        let post = include_str!("shaders/stage/post.wgsl");
        let encode = "fn encode_out(c: vec3<f32>) -> vec3<f32> { return c; }";
        let sources = [
            format!("{common}\n{}", include_str!("shaders/stage/model.wgsl")),
            format!("{common}\n{}", include_str!("shaders/stage/city.wgsl")),
            format!("{common}\n{}", include_str!("shaders/stage/lyric.wgsl")),
            format!("{encode}\n{post}"),
            include_str!("shaders/stage/nv12.wgsl").to_string(),
        ];
        for src in sources {
            let module = naga::front::wgsl::parse_str(&src)
                .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&src)));
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::all(),
            )
            .validate(&module)
            .expect("stage shader validation failed");
        }
    }

    #[test]
    fn all_wgsl_shaders_validate_with_naga() {
        validate_wgsl("scene.wgsl", include_str!("shaders/scene.wgsl"));
        validate_wgsl("city.wgsl", include_str!("shaders/city.wgsl"));
        validate_wgsl("bloom.wgsl", include_str!("shaders/bloom.wgsl"));
        validate_wgsl("stage_post.wgsl", include_str!("shaders/stage_post.wgsl"));
        validate_wgsl("silhouette.wgsl", include_str!("shaders/silhouette.wgsl"));
        validate_wgsl("lyric_wall.wgsl", include_str!("shaders/lyric_wall.wgsl"));
        validate_wgsl("nv12.wgsl", include_str!("shaders/nv12.wgsl"));
    }

    #[test]
    fn verification_and_scan_city_geometries_are_valid() {
        let debug_geom = DebugSceneGeometry::build_verification_scene();
        assert_eq!(debug_geom.solid_vertices.len() % 3, 0);
        assert_eq!(debug_geom.line_vertices.len() % 2, 0);

        let city = ScanCityGeometry::build(2026_1218);
        assert!(!city.face_vertices.is_empty());
        assert!(!city.segs.is_empty());
        assert!(!city.points.is_empty());
        assert!(!city.lyric_facades.is_empty());
        assert_eq!(city.face_vertices.len() % 3, 0);

        let mut train_segs = Vec::new();
        city.train_segs_into(1.5, &mut train_segs);
        // 7両編成 * 14線分/両 = 98線分
        assert!(train_segs.is_empty() || train_segs.len() == 98);

        let sil = silhouette::build_performer_silhouette();
        assert!(!sil.is_empty());
        assert_eq!(sil.len() % 3, 0);
    }

    #[test]
    fn lyric_facade_selection_avoids_center_safe_zone() {
        let city = ScanCityGeometry::build(2026_1218);
        let engine = CameraEngine::default();
        let params = camera_engine::MmdCameraParams {
            vmd_frame: 0.0,
            target_position: [0.0, 10.0, 0.0],
            rotation: [0.0, 0.0, 0.0],
            distance: -45.0,
            fov_deg: 30.0,
            perspective: true,
        };
        let state = engine.converter.to_lucid_camera(&params);
        let view = state.view_matrix();
        let projection = engine.projection.build(&state, 1920, 1080);
        let cam = camera_engine::EvaluatedCamera {
            raw_mmd: params,
            restored_mmd: engine.converter.restore_mmd_camera(&params),
            state,
            view,
            projection,
            view_proj: projection * view,
        };

        let facade = select_lyric_facade(&city.lyric_facades, &cam, 1920, 1080);
        let sp = project_world_to_screen(cam.view_proj, facade.center, 1920, 1080).unwrap();
        let sx = sp.x / 1920.0;
        let sy = sp.y / 1080.0;
        let in_center_safe_zone = (0.33..=0.67).contains(&sx) && sy >= 0.34;
        assert!(
            !in_center_safe_zone,
            "lyric facade landed inside center safe zone: ({sx:.2}, {sy:.2})"
        );
        // 座標変換ヘルパーとの整合確認
        let _ = CoordinateConverter::mmd_point_to_lucid(glam::Vec3::ZERO);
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
