//! MMD 互換の透視投影・平行投影行列の構築（wgpu 深度範囲 z ∈ [0, 1]、右手系・列優先）。

use glam::{Mat4, Vec3, Vec4};

use crate::coordinate::CameraState;

/// 投影設定（Near/Far クリップ面、平行投影の最小半径など）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProjectionConfig {
    pub near: f32,
    pub far: f32,
    /// 平行投影時に `|distance|` が極端に小さい場合の下限距離。
    pub ortho_min_distance: f32,
}

impl Default for ProjectionConfig {
    fn default() -> Self {
        Self {
            near: 0.5,
            far: 10_000.0,
            ortho_min_distance: 1.0,
        }
    }
}

/// スクリーン座標への投影結果（Level 3 数値比較・デバッグ検証用）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenPoint {
    pub x: f32,
    pub y: f32,
    /// wgpu NDC 深度 (`0.0` = near, `1.0` = far)。
    pub ndc_z: f32,
    pub clip_w: f32,
}

/// MMD 互換の投影行列ビルダー。
#[derive(Debug, Clone, Copy, Default)]
pub struct ProjectionBuilder {
    pub config: ProjectionConfig,
}

impl ProjectionBuilder {
    pub const fn new(config: ProjectionConfig) -> Self {
        Self { config }
    }

    /// `CameraState` と出力解像度 `(width, height)` から投影行列を構築する。
    ///
    /// - 透視投影: 垂直 FOV (`fov_deg`) 基準、右手系・列優先・深度 `[0, 1]`（`sui-sfc/Lucid` と同一）。
    /// - 平行投影: 注視点平面上で透視投影と同じ縦幅 (`|distance| * tan(fov/2)`) になる正射影。
    pub fn build(&self, camera: &CameraState, width: u32, height: u32) -> Mat4 {
        let aspect = (width.max(1) as f32) / (height.max(1) as f32);
        let fov_rad = camera.fov_deg.clamp(1.0, 179.0).to_radians();

        if camera.perspective {
            perspective_rh_zo(fov_rad, aspect, self.config.near, self.config.far)
        } else {
            let eff_dist = camera.distance.abs().max(self.config.ortho_min_distance);
            let half_h = eff_dist * (fov_rad * 0.5).tan();
            let half_w = half_h * aspect;
            Mat4::orthographic_rh(
                -half_w,
                half_w,
                -half_h,
                half_h,
                self.config.near,
                self.config.far,
            )
        }
    }
}

/// 右手系・列優先・深度 `0..1` の透視投影行列。
///
/// `sui-sfc/Lucid` の `crates/lucid/src/city.rs::perspective` と完全に同一の式。
pub fn perspective_rh_zo(fovy_rad: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
    let f = 1.0 / (fovy_rad * 0.5).tan();
    Mat4::from_cols_array_2d(&[
        [f / aspect, 0.0, 0.0, 0.0],
        [0.0, f, 0.0, 0.0],
        [0.0, 0.0, far / (near - far), -1.0],
        [0.0, 0.0, near * far / (near - far), 0.0],
    ])
}

/// Lucid ワールド座標系の点を出力画像上のピクセル座標へ投影する。
///
/// カメラ背後 (`clip.w <= 0`) の場合は `None` を返す。
pub fn project_world_to_screen(
    view_proj: Mat4,
    world_pos: Vec3,
    width: u32,
    height: u32,
) -> Option<ScreenPoint> {
    let clip: Vec4 = view_proj * world_pos.extend(1.0);
    if clip.w <= 1e-6 {
        return None;
    }
    let ndc = clip.truncate() / clip.w;
    let x = (ndc.x * 0.5 + 0.5) * (width as f32);
    let y = (0.5 - ndc.y * 0.5) * (height as f32);
    Some(ScreenPoint {
        x,
        y,
        ndc_z: ndc.z,
        clip_w: clip.w,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coordinate::CoordinateConverter;
    use crate::evaluator::MmdCameraParams;

    fn cam_with(fov_deg: f32, distance: f32, perspective: bool) -> CameraState {
        let params = MmdCameraParams {
            vmd_frame: 0.0,
            target_position: [0.0, 0.0, 0.0],
            rotation: [0.0, 0.0, 0.0],
            distance,
            fov_deg,
            perspective,
        };
        CoordinateConverter::default().to_lucid_camera(&params)
    }

    #[test]
    fn tc008_fov_change_scales_projected_size_as_expected() {
        let builder = ProjectionBuilder::default();
        let cam30 = cam_with(30.0, -45.0, true);
        let cam60 = cam_with(60.0, -45.0, true);

        let vp30 = builder.build(&cam30, 1920, 1080) * cam30.view_matrix();
        let vp60 = builder.build(&cam60, 1920, 1080) * cam60.view_matrix();

        let p_up = CoordinateConverter::mmd_point_to_lucid(Vec3::new(0.0, 10.0, 0.0));
        let s30 = project_world_to_screen(vp30, p_up, 1920, 1080).unwrap();
        let s60 = project_world_to_screen(vp60, p_up, 1920, 1080).unwrap();

        // FOV が広くなるとオブジェクトは画面中心 (y=540) に近づき、小さく映る
        let dy30 = (540.0 - s30.y).abs();
        let dy60 = (540.0 - s60.y).abs();
        assert!(dy30 > dy60 * 1.5, "dy30={dy30}, dy60={dy60}");

        // 理論比: tan(30°/2) / tan(60°/2) = dy60 / dy30
        let expected_ratio = (15.0_f32.to_radians().tan()) / (30.0_f32.to_radians().tan());
        assert!(((dy60 / dy30) - expected_ratio).abs() < 1e-4);
    }

    #[test]
    fn tc009_orthographic_removes_depth_foreshortening() {
        let builder = ProjectionBuilder::default();
        let cam_persp = cam_with(30.0, -45.0, true);
        let cam_ortho = cam_with(30.0, -45.0, false);

        let vp_p = builder.build(&cam_persp, 1920, 1080) * cam_persp.view_matrix();
        let vp_o = builder.build(&cam_ortho, 1920, 1080) * cam_ortho.view_matrix();

        let near_pt = CoordinateConverter::mmd_point_to_lucid(Vec3::new(10.0, 0.0, 0.0));
        let far_pt = CoordinateConverter::mmd_point_to_lucid(Vec3::new(10.0, 0.0, 20.0));

        // 透視投影では奥の点のほうが中心 (x=960) に寄る
        let sp_near = project_world_to_screen(vp_p, near_pt, 1920, 1080).unwrap();
        let sp_far = project_world_to_screen(vp_p, far_pt, 1920, 1080).unwrap();
        assert!(sp_near.x > sp_far.x + 10.0);

        // 平行投影では奥の点でも X 座標が変化しない
        let so_near = project_world_to_screen(vp_o, near_pt, 1920, 1080).unwrap();
        let so_far = project_world_to_screen(vp_o, far_pt, 1920, 1080).unwrap();
        assert!((so_near.x - so_far.x).abs() < 1e-3);
        // かつ注視点平面上の点は透視投影と同一のスクリーン座標に一致する
        assert!((sp_near.x - so_near.x).abs() < 1e-2);
    }

    #[test]
    fn depth_range_matches_wgpu_zero_to_one() {
        let builder = ProjectionBuilder::default();
        let cam = cam_with(30.0, -45.0, true);
        let vp = builder.build(&cam, 1920, 1080) * cam.view_matrix();

        let origin = project_world_to_screen(vp, Vec3::ZERO, 1920, 1080).unwrap();
        assert!(origin.ndc_z > 0.0 && origin.ndc_z < 1.0);
        assert!((origin.x - 960.0).abs() < 1e-3);
        assert!((origin.y - 540.0).abs() < 1e-3);
    }
}
