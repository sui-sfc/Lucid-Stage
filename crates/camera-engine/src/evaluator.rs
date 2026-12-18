//! VMD カメラキーフレームの決定的評価エンジン。
//!
//! 時間経過による累積更新は一切行わず、指定されたフレーム時刻から直接カメラパラメータを計算する。

use vmd_core::{CameraChannel, CameraKeyframe, VmdCameraMotion};

use crate::bezier::eval_mmd_bezier;
use crate::timeline::TimelinePosition;

/// 回転補間の評価方式。
///
/// MMD カメラは各軸オイラー角を Rotation チャンネルのベジェ曲線で独立補間するのが標準だが、
/// 実機比較時に差分検証できるようオプション化している。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RotationInterpolationMode {
    /// MMD 標準互換: オイラー角 [rx, ry, rz] の各成分を Rotation ベジェ曲線で補間する。
    #[default]
    MmdEulerBezier,
}

/// カメラ評価エンジンの設定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EvaluatorConfig {
    pub rotation_mode: RotationInterpolationMode,
    /// 隣接キーフレーム（`k1.frame - k0.frame == 1`）の区間をカット切り替えとして扱い、
    /// サブフレーム評価時に補間せず `k0` を保持する（MMD 互換）。
    pub cut_on_adjacent_frames: bool,
}

impl Default for EvaluatorConfig {
    fn default() -> Self {
        Self {
            rotation_mode: RotationInterpolationMode::MmdEulerBezier,
            cut_on_adjacent_frames: true,
        }
    }
}

/// 補間後の生 MMD カメラパラメータ（座標変換前）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MmdCameraParams {
    /// 評価した VMD フレーム時刻（30fps 基準）。
    pub vmd_frame: f64,
    /// MMD 座標系でのカメラ注視点 `[x, y, z]`。
    pub target_position: [f32; 3],
    /// MMD 座標系でのオイラー回転 `[rx, ry, rz]` (radians)。
    pub rotation: [f32; 3],
    /// 注視点からのカメラ距離（MMD では通常負値が手前）。
    pub distance: f32,
    /// 垂直視野角 (degrees)。
    pub fov_deg: f32,
    /// 透視投影が有効か (`true` = 透視投影, `false` = 平行投影)。
    pub perspective: bool,
}

impl MmdCameraParams {
    fn from_keyframe(kf: &CameraKeyframe, vmd_frame: f64) -> Self {
        Self {
            vmd_frame,
            target_position: kf.position,
            rotation: kf.rotation,
            distance: kf.distance,
            fov_deg: kf.view_angle as f32,
            perspective: kf.is_perspective(),
        }
    }
}

/// `TimelinePosition` に対応する生 MMD カメラパラメータを評価する。
pub fn evaluate_timeline_raw(
    motion: &VmdCameraMotion,
    pos: TimelinePosition,
    config: EvaluatorConfig,
) -> Option<MmdCameraParams> {
    evaluate_vmd_frame_raw(motion, pos.to_vmd_frame(), config)
}

/// 整数フレーム番号（30fps 基準）に対応する生 MMD カメラパラメータを評価する。
pub fn evaluate_integer_frame_raw(
    motion: &VmdCameraMotion,
    frame: u32,
    config: EvaluatorConfig,
) -> Option<MmdCameraParams> {
    evaluate_vmd_frame_raw(motion, f64::from(frame), config)
}

/// 任意の VMD フレーム時刻（サブフレーム含む）から決定的に生 MMD カメラパラメータを評価する。
pub fn evaluate_vmd_frame_raw(
    motion: &VmdCameraMotion,
    frame: f64,
    config: EvaluatorConfig,
) -> Option<MmdCameraParams> {
    let kfs = &motion.keyframes;
    if kfs.is_empty() {
        return None;
    }

    // 最初のキーフレーム以前 -> 先頭キーフレームを保持
    let first = &kfs[0];
    if frame <= f64::from(first.frame_number) {
        return Some(MmdCameraParams::from_keyframe(first, frame));
    }

    // 最後のキーフレーム以降 -> 末尾キーフレームを保持
    let last = &kfs[kfs.len() - 1];
    if frame >= f64::from(last.frame_number) {
        return Some(MmdCameraParams::from_keyframe(last, frame));
    }

    // frame_number <= frame となる最後のキーフレームを二分探索で特定
    let idx = kfs.partition_point(|kf| f64::from(kf.frame_number) <= frame);
    // first < frame < last なので 1 <= idx < kfs.len() が保証される
    let k0 = &kfs[idx - 1];
    let k1 = &kfs[idx];

    let f0 = f64::from(k0.frame_number);
    let f1 = f64::from(k1.frame_number);

    if (frame - f0).abs() <= 1e-9 {
        return Some(MmdCameraParams::from_keyframe(k0, frame));
    }
    if (frame - f1).abs() <= 1e-9 {
        return Some(MmdCameraParams::from_keyframe(k1, frame));
    }

    // 隣接フレーム（1フレーム差のカット切り替え）時のサブフレーム保持
    if config.cut_on_adjacent_frames && k1.frame_number == k0.frame_number + 1 {
        return Some(MmdCameraParams::from_keyframe(k0, frame));
    }

    let x = ((frame - f0) / (f1 - f0)).clamp(0.0, 1.0);

    // MMD 仕様: k0 -> k1 間の補間カーブは終了側キーフレーム k1 に格納されている
    let tx = eval_mmd_bezier(k1.channel_bezier(CameraChannel::PositionX), x);
    let ty = eval_mmd_bezier(k1.channel_bezier(CameraChannel::PositionY), x);
    let tz = eval_mmd_bezier(k1.channel_bezier(CameraChannel::PositionZ), x);
    let trot = eval_mmd_bezier(k1.channel_bezier(CameraChannel::Rotation), x);
    let tdist = eval_mmd_bezier(k1.channel_bezier(CameraChannel::Distance), x);
    let tfov = eval_mmd_bezier(k1.channel_bezier(CameraChannel::ViewAngle), x);

    let target_position = [
        lerp(k0.position[0], k1.position[0], tx),
        lerp(k0.position[1], k1.position[1], ty),
        lerp(k0.position[2], k1.position[2], tz),
    ];

    let rotation = match config.rotation_mode {
        RotationInterpolationMode::MmdEulerBezier => [
            lerp(k0.rotation[0], k1.rotation[0], trot),
            lerp(k0.rotation[1], k1.rotation[1], trot),
            lerp(k0.rotation[2], k1.rotation[2], trot),
        ],
    };

    let distance = lerp(k0.distance, k1.distance, tdist);
    let fov_deg = lerp(k0.view_angle as f32, k1.view_angle as f32, tfov);
    // Perspective は離散評価: 区間中は開始キーフレーム k0 の値を維持する
    let perspective = k0.is_perspective();

    Some(MmdCameraParams {
        vmd_frame: frame,
        target_position,
        rotation,
        distance,
        fov_deg,
        perspective,
    })
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[cfg(test)]
mod tests {
    use super::*;
    use vmd_core::{
        LINEAR_INTERPOLATION, ParseOptions, encode_vmd_camera_bytes, parse_vmd_camera_bytes,
    };

    fn make_motion(kfs: Vec<CameraKeyframe>) -> VmdCameraMotion {
        let bytes = encode_vmd_camera_bytes(&kfs);
        parse_vmd_camera_bytes(&bytes, ParseOptions::default()).unwrap()
    }

    #[test]
    fn before_first_and_after_last_keyframe_clamp() {
        let motion = make_motion(vec![
            CameraKeyframe {
                frame_number: 10,
                distance: -40.0,
                position: [1.0, 2.0, 3.0],
                rotation: [0.0, 0.0, 0.0],
                interpolation: LINEAR_INTERPOLATION,
                view_angle: 30,
                perspective: 0,
            },
            CameraKeyframe {
                frame_number: 20,
                distance: -20.0,
                position: [11.0, 12.0, 13.0],
                rotation: [0.0, 1.0, 0.0],
                interpolation: LINEAR_INTERPOLATION,
                view_angle: 50,
                perspective: 1,
            },
        ]);

        let at_0 = evaluate_integer_frame_raw(&motion, 0, EvaluatorConfig::default()).unwrap();
        assert_eq!(at_0.distance, -40.0);
        assert_eq!(at_0.target_position, [1.0, 2.0, 3.0]);
        assert!(at_0.perspective);

        let at_100 = evaluate_integer_frame_raw(&motion, 100, EvaluatorConfig::default()).unwrap();
        assert_eq!(at_100.distance, -20.0);
        assert_eq!(at_100.target_position, [11.0, 12.0, 13.0]);
        assert!(!at_100.perspective);
    }

    #[test]
    fn tc007_tc012_per_channel_bezier_and_random_access_determinism() {
        // X は線形、Y は強い ease-in (100, 0)-(127, 20)
        let mut interp = LINEAR_INTERPOLATION;
        interp[4] = 100; // Y x1
        interp[5] = 127; // Y x2
        interp[6] = 0; // Y y1
        interp[7] = 20; // Y y2

        let motion = make_motion(vec![
            CameraKeyframe {
                frame_number: 0,
                distance: -50.0,
                position: [0.0, 0.0, 0.0],
                rotation: [0.0, 0.0, 0.0],
                interpolation: LINEAR_INTERPOLATION,
                view_angle: 30,
                perspective: 0,
            },
            CameraKeyframe {
                frame_number: 100,
                distance: -10.0,
                position: [100.0, 100.0, 0.0],
                rotation: [0.0, 0.0, 0.0],
                interpolation: interp,
                view_angle: 60,
                perspective: 1,
            },
        ]);

        let mid = evaluate_integer_frame_raw(&motion, 50, EvaluatorConfig::default()).unwrap();
        // X は線形なので 50.0
        assert!((mid.target_position[0] - 50.0).abs() < 1e-3);
        // Y は ease-in なので 50.0 より明らかに小さい
        assert!(
            mid.target_position[1] < 25.0,
            "expected ease-in Y < 25.0, got {}",
            mid.target_position[1]
        );
        // Perspective は区間中 k0 (true) を維持し、frame 100 で k1 (false) に切り替わる
        assert!(mid.perspective);
        let end = evaluate_integer_frame_raw(&motion, 100, EvaluatorConfig::default()).unwrap();
        assert!(!end.perspective);

        // 逆方向ジャンプやランダムアクセスでも完全に同一結果になる（決定性）
        let _ = evaluate_integer_frame_raw(&motion, 90, EvaluatorConfig::default()).unwrap();
        let _ = evaluate_integer_frame_raw(&motion, 10, EvaluatorConfig::default()).unwrap();
        let mid_again =
            evaluate_integer_frame_raw(&motion, 50, EvaluatorConfig::default()).unwrap();
        assert_eq!(mid, mid_again);
    }

    #[test]
    fn adjacent_keyframe_cut_holds_k0_on_subframe() {
        let motion = make_motion(vec![
            CameraKeyframe {
                frame_number: 10,
                distance: -40.0,
                position: [0.0, 0.0, 0.0],
                rotation: [0.0, 0.0, 0.0],
                interpolation: LINEAR_INTERPOLATION,
                view_angle: 30,
                perspective: 0,
            },
            CameraKeyframe {
                frame_number: 11,
                distance: -10.0,
                position: [50.0, 0.0, 0.0],
                rotation: [0.0, 0.0, 0.0],
                interpolation: LINEAR_INTERPOLATION,
                view_angle: 60,
                perspective: 0,
            },
        ]);

        let sub = evaluate_vmd_frame_raw(&motion, 10.5, EvaluatorConfig::default()).unwrap();
        assert_eq!(sub.target_position[0], 0.0);
        assert_eq!(sub.distance, -40.0);
    }
}
