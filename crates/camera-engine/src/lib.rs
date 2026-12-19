//! Camera Engine: MMD カメラ補間・時間軸管理・座標変換・カメラ姿勢復元・投影行列構築。

pub mod auto_camera;
pub mod bezier;
pub mod coordinate;
pub mod evaluator;
pub mod projection;
pub mod timeline;

use glam::Mat4;
use vmd_core::VmdCameraMotion;

pub use auto_camera::{
    AutoCameraConfig, CameraScore, KeyframeAdjustment, RoundtripReport,
    SMOOTH_CAMERA_INTERPOLATION, Section as CameraSection, SectionKind as CameraSectionKind,
    apply_manual_adjustments, generate_auto_camera, verify_vmd_roundtrip,
};
pub use bezier::eval_mmd_bezier;
pub use coordinate::{CameraState, CoordinateConverter, MmdCameraConvention, MmdRestoredCamera};
pub use evaluator::{
    EvaluatorConfig, MmdCameraParams, RotationInterpolationMode, evaluate_integer_frame_raw,
    evaluate_timeline_raw, evaluate_vmd_frame_raw,
};
pub use projection::{
    ProjectionBuilder, ProjectionConfig, ScreenPoint, perspective_rh_zo, project_world_to_screen,
};
pub use timeline::{TimelinePosition, VMD_BASE_FPS};

/// 1 フレーム分の完全なカメラ評価結果（GUI プレビュー・オフライン PNG 出力の共通インターフェース）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EvaluatedCamera {
    /// 座標変換前の MMD パラメータ。
    pub raw_mmd: MmdCameraParams,
    /// MMD 座標系で復元したカメラ姿勢（デバッグ・ログ用）。
    pub restored_mmd: MmdRestoredCamera,
    /// 座標変換後の Lucid 右手系カメラ状態。
    pub state: CameraState,
    /// View 行列（右手系・列優先）。
    pub view: Mat4,
    /// Projection 行列（右手系・列優先・深度 `0..1`）。
    pub projection: Mat4,
    /// `projection * view`。
    pub view_proj: Mat4,
}

/// VMD → 補間 → MMD 復元 → 座標変換 → 投影行列構築 を一貫して行う統合エンジン。
#[derive(Debug, Clone, Copy, Default)]
pub struct CameraEngine {
    pub evaluator: EvaluatorConfig,
    pub converter: CoordinateConverter,
    pub projection: ProjectionBuilder,
}

impl CameraEngine {
    /// `TimelinePosition` と出力解像度から決定的にカメラ状態を評価する。
    pub fn evaluate_timeline(
        &self,
        motion: &VmdCameraMotion,
        pos: TimelinePosition,
        width: u32,
        height: u32,
    ) -> Option<EvaluatedCamera> {
        self.evaluate_vmd_frame(motion, pos.to_vmd_frame(), width, height)
    }

    /// 整数フレーム番号（30fps 基準）と出力解像度から決定的にカメラ状態を評価する。
    pub fn evaluate_frame(
        &self,
        motion: &VmdCameraMotion,
        frame: u32,
        width: u32,
        height: u32,
    ) -> Option<EvaluatedCamera> {
        self.evaluate_vmd_frame(motion, f64::from(frame), width, height)
    }

    /// 任意の VMD フレーム時刻（サブフレーム含む）から決定的にカメラ状態を評価する。
    pub fn evaluate_vmd_frame(
        &self,
        motion: &VmdCameraMotion,
        vmd_frame: f64,
        width: u32,
        height: u32,
    ) -> Option<EvaluatedCamera> {
        let raw_mmd = evaluate_vmd_frame_raw(motion, vmd_frame, self.evaluator)?;
        let restored_mmd = self.converter.restore_mmd_camera(&raw_mmd);
        let state = self.converter.to_lucid_camera(&raw_mmd);
        let view = state.view_matrix();
        let projection = self.projection.build(&state, width, height);
        let view_proj = projection * view;

        Some(EvaluatedCamera {
            raw_mmd,
            restored_mmd,
            state,
            view,
            projection,
            view_proj,
        })
    }
}
