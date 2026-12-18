//! Rendering Engine: wgpu / WGSL による検証用 3D シーン描画および PNG フレームキャプチャ。
//!
//! VMD バイナリ構造には一切依存せず、`camera-engine` の `EvaluatedCamera` のみを受け取る。

pub mod capture;
pub mod geometry;
pub mod scene;
pub mod stage;

use std::path::PathBuf;
use thiserror::Error;

pub use capture::{OFFSCREEN_COLOR_FORMAT, OffscreenPngRenderer, frame_png_path};
pub use geometry::{
    DebugSceneGeometry, REFERENCE_POINTS_MMD, SceneVertex, build_target_marker_lines,
};
pub use scene::{CLEAR_COLOR, DEPTH_FORMAT, SceneRenderer};

/// レンダリングおよび PNG 保存エラー。
#[derive(Debug, Error)]
pub enum RendererError {
    #[error("GPU initialization failed: {0}")]
    GpuInit(String),

    #[error("GPU framebuffer readback failed: {0}")]
    Readback(String),

    #[error("failed to save PNG to '{path}': {reason}")]
    PngSave { path: PathBuf, reason: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wgsl_scene_shader_validates_with_naga() {
        let src = include_str!("shaders/scene.wgsl");
        let module = naga::front::wgsl::parse_str(src).expect("scene.wgsl parse failed");
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        );
        validator
            .validate(&module)
            .expect("scene.wgsl validation failed");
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
    fn verification_scene_contains_required_geometry() {
        let geom = DebugSceneGeometry::build_verification_scene();
        assert!(!geom.solid_vertices.is_empty());
        assert!(!geom.line_vertices.is_empty());
        // ソリッドは三角形リストなので 3 の倍数、ラインは 2 の倍数
        assert_eq!(geom.solid_vertices.len() % 3, 0);
        assert_eq!(geom.line_vertices.len() % 2, 0);
    }

    #[test]
    fn frame_png_naming_matches_spec() {
        let p = frame_png_path(std::path::Path::new("out"), 42);
        assert_eq!(p, PathBuf::from("out/frame_000042.png"));
    }
}
