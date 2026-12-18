//! MMD 座標系（左手系 Y-up）と Lucid 内部座標系（右手系 Y-up）の変換、
//! および VMD カメラパラメータからのカメラ姿勢復元。
//!
//! 座標変換はこのモジュールに一元化し、レンダリング処理側へ分散させない。

use glam::{Mat3, Mat4, Vec3};

use crate::evaluator::MmdCameraParams;

/// MMD カメラ回転規約の設定。
///
/// 実機比較（Step 8）で回転符号・順序の微調整が必要になった場合に
/// 一箇所で検証・確定できるよう明示的に構造化している。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MmdCameraConvention {
    /// VMD カメラの X 回転は MMD 内部表現と符号が反転しているため既定で反転する。
    pub invert_vmd_rot_x: bool,
    pub invert_vmd_rot_y: bool,
    pub invert_vmd_rot_z: bool,
}

impl Default for MmdCameraConvention {
    fn default() -> Self {
        Self {
            invert_vmd_rot_x: true,
            invert_vmd_rot_y: false,
            invert_vmd_rot_z: false,
        }
    }
}

/// 座標変換後の Lucid ワールド座標系（右手系 Y-up）におけるカメラ状態。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraState {
    /// 評価した VMD フレーム時刻。
    pub vmd_frame: f64,
    /// Lucid 右手系でのカメラ注視点。
    pub target_position: Vec3,
    /// Lucid 右手系でのカメラ位置 (eye)。
    pub camera_position: Vec3,
    /// Lucid 右手系でのカメラ前方向（単位ベクトル）。
    pub forward: Vec3,
    /// Lucid 右手系でのカメラ上方向（単位ベクトル）。
    pub up: Vec3,
    /// Lucid 右手系でのカメラ右方向（単位ベクトル）。
    pub right: Vec3,
    /// VMD 由来の生回転角 `[rx, ry, rz]` (radians, デバッグ・ログ用)。
    pub raw_rotation: Vec3,
    /// VMD 由来の距離（通常負値が手前）。
    pub distance: f32,
    /// 垂直視野角 (degrees)。
    pub fov_deg: f32,
    /// 透視投影が有効か。
    pub perspective: bool,
}

impl CameraState {
    /// Lucid 右手系（列優先）の View 行列を構築する。
    ///
    /// `sui-sfc/Lucid` の `look_at` と数学的に同一の定義を用いる。
    pub fn view_matrix(&self) -> Mat4 {
        let f = self.forward.normalize();
        let s = f.cross(self.up).normalize();
        let u = s.cross(f);
        Mat4::from_cols_array_2d(&[
            [s.x, u.x, -f.x, 0.0],
            [s.y, u.y, -f.y, 0.0],
            [s.z, u.z, -f.z, 0.0],
            [
                -s.dot(self.camera_position),
                -u.dot(self.camera_position),
                f.dot(self.camera_position),
                1.0,
            ],
        ])
    }
}

/// MMD 座標系（左手系 Y-up）での復元済みカメラ姿勢（座標変換前のデバッグ出力用）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MmdRestoredCamera {
    pub target_position: Vec3,
    pub camera_position: Vec3,
    pub forward: Vec3,
    pub up: Vec3,
}

/// MMD 座標系 ⇔ Lucid 内部座標系（右手系 Y-up）の一元変換レイヤー。
#[derive(Debug, Clone, Copy, Default)]
pub struct CoordinateConverter {
    pub convention: MmdCameraConvention,
}

impl CoordinateConverter {
    pub const fn new(convention: MmdCameraConvention) -> Self {
        Self { convention }
    }

    /// MMD 左手系の位置ベクトルを Lucid 右手系の位置ベクトルへ変換する (`z` 反転)。
    #[inline]
    pub fn mmd_point_to_lucid(p: Vec3) -> Vec3 {
        Vec3::new(p.x, p.y, -p.z)
    }

    /// MMD 左手系の方向ベクトルを Lucid 右手系の方向ベクトルへ変換する (`z` 反転)。
    #[inline]
    pub fn mmd_dir_to_lucid(d: Vec3) -> Vec3 {
        Vec3::new(d.x, d.y, -d.z)
    }

    /// MMD 左手系でカメラの注視点・距離・回転からカメラ位置・視線・アップベクトルを復元する。
    pub fn restore_mmd_camera(&self, params: &MmdCameraParams) -> MmdRestoredCamera {
        let target = Vec3::from_array(params.target_position);
        let rx = if self.convention.invert_vmd_rot_x {
            -params.rotation[0]
        } else {
            params.rotation[0]
        };
        let ry = if self.convention.invert_vmd_rot_y {
            -params.rotation[1]
        } else {
            params.rotation[1]
        };
        let rz = if self.convention.invert_vmd_rot_z {
            -params.rotation[2]
        } else {
            params.rotation[2]
        };

        // 左手系 (DirectX) の回転行列 R = R_y(ry) * R_x(rx) * R_z(rz)
        let rot = mmd_lh_rotation_yxz(rx, ry, rz);

        // MMD では distance < 0 のとき注視点の -Z 側（手前）にカメラが位置し、+Z 方向を見る
        let offset = rot * Vec3::new(0.0, 0.0, params.distance);
        let camera_position = target + offset;

        let forward = if params.distance <= 0.0 {
            (rot * Vec3::Z).normalize()
        } else {
            (rot * -Vec3::Z).normalize()
        };
        let up = (rot * Vec3::Y).normalize();

        MmdRestoredCamera {
            target_position: target,
            camera_position,
            forward,
            up,
        }
    }

    /// 補間済みの MMD カメラパラメータを復元し、Lucid 右手系の `CameraState` へ変換する。
    pub fn to_lucid_camera(&self, params: &MmdCameraParams) -> CameraState {
        let mmd = self.restore_mmd_camera(params);

        let target_position = Self::mmd_point_to_lucid(mmd.target_position);
        let camera_position = Self::mmd_point_to_lucid(mmd.camera_position);
        let forward = Self::mmd_dir_to_lucid(mmd.forward).normalize();
        let up_raw = Self::mmd_dir_to_lucid(mmd.up).normalize();
        let right = forward.cross(up_raw).normalize();
        let up = right.cross(forward).normalize();

        CameraState {
            vmd_frame: params.vmd_frame,
            target_position,
            camera_position,
            forward,
            up,
            right,
            raw_rotation: Vec3::from_array(params.rotation),
            distance: params.distance,
            fov_deg: params.fov_deg,
            perspective: params.perspective,
        }
    }

    /// Lucid 右手系の位置ベクトルを MMD 左手系へ戻す (`z` 反転)。
    #[inline]
    pub fn lucid_point_to_mmd(p: Vec3) -> Vec3 {
        Vec3::new(p.x, p.y, -p.z)
    }

    /// Lucid 右手系の方向ベクトルを MMD 左手系へ戻す (`z` 反転)。
    #[inline]
    pub fn lucid_dir_to_mmd(d: Vec3) -> Vec3 {
        Vec3::new(d.x, d.y, -d.z)
    }

    /// Lucid 右手系のカメラ姿勢（注視点・カメラ位置・上ベクトル・画角・透視フラグ）を
    /// MMD VMD の `CameraKeyframe` へ逆変換する（P0 読み込み変換の正確な逆写像）。
    #[allow(clippy::too_many_arguments)]
    pub fn lucid_camera_to_mmd_keyframe(
        &self,
        frame_number: u32,
        target_lucid: Vec3,
        eye_lucid: Vec3,
        up_lucid: Vec3,
        fov_deg: u32,
        perspective: bool,
        interpolation: [u8; 24],
    ) -> vmd_core::CameraKeyframe {
        let target_mmd = Self::lucid_point_to_mmd(target_lucid);
        let eye_mmd = Self::lucid_point_to_mmd(eye_lucid);
        let diff = target_mmd - eye_mmd;
        let dist_abs = diff.length().max(1e-3);
        let forward_mmd = diff / dist_abs;

        // forward_mmd = R_y(ry) * R_x(rx) * (0, 0, 1) = (sin(ry)*cos(rx), -sin(rx), cos(ry)*cos(rx))
        let rx = (-forward_mmd.y).clamp(-1.0, 1.0).asin();
        let ry = forward_mmd.x.atan2(forward_mmd.z);

        // ロール角 rz: base_rot = R_y(ry) * R_x(rx)
        let base_rot = mmd_lh_rotation_yxz(rx, ry, 0.0);
        let base_right = base_rot * Vec3::X;
        let base_up = base_rot * Vec3::Y;

        let up_mmd_raw = Self::lucid_dir_to_mmd(up_lucid);
        // forward に直交する成分を射影して正規化
        let up_ortho = (up_mmd_raw - forward_mmd * up_mmd_raw.dot(forward_mmd))
            .try_normalize()
            .unwrap_or(base_up);
        let cz = up_ortho.dot(base_up);
        let sz = -up_ortho.dot(base_right);
        let rz = sz.atan2(cz);

        let vmd_rx = if self.convention.invert_vmd_rot_x { -rx } else { rx };
        let vmd_ry = if self.convention.invert_vmd_rot_y { -ry } else { ry };
        let vmd_rz = if self.convention.invert_vmd_rot_z { -rz } else { rz };

        vmd_core::CameraKeyframe {
            frame_number,
            distance: -dist_abs,
            position: target_mmd.to_array(),
            rotation: [vmd_rx, vmd_ry, vmd_rz],
            interpolation,
            view_angle: fov_deg.clamp(1, 179),
            perspective: if perspective { 0 } else { 1 },
        }
    }
}

/// 左手系（DirectX 互換）の軸回転行列（列ベクトル適用）。
///
/// 左手系での正回転（親指を軸の正方向に向けたときの左手の指の向き）：
/// - R_x(a): y' = y cos a - z sin a, z' = y sin a + z cos a
/// - R_y(a): x' = x cos a + z sin a, z' = -x sin a + z cos a
/// - R_z(a): x' = x cos a - y sin a, y' = x sin a + y cos a
fn mmd_lh_rotation_yxz(rx: f32, ry: f32, rz: f32) -> Mat3 {
    let (sx, cx) = rx.sin_cos();
    let (sy, cy) = ry.sin_cos();
    let (sz, cz) = rz.sin_cos();

    let rot_x = Mat3::from_cols(
        Vec3::new(1.0, 0.0, 0.0),
        Vec3::new(0.0, cx, sx),
        Vec3::new(0.0, -sx, cx),
    );
    let rot_y = Mat3::from_cols(
        Vec3::new(cy, 0.0, -sy),
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::new(sy, 0.0, cy),
    );
    let rot_z = Mat3::from_cols(
        Vec3::new(cz, sz, 0.0),
        Vec3::new(-sz, cz, 0.0),
        Vec3::new(0.0, 0.0, 1.0),
    );

    rot_y * rot_x * rot_z
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::FRAC_PI_2;

    fn default_params() -> MmdCameraParams {
        MmdCameraParams {
            vmd_frame: 0.0,
            target_position: [0.0, 0.0, 0.0],
            rotation: [0.0, 0.0, 0.0],
            distance: -45.0,
            fov_deg: 30.0,
            perspective: true,
        }
    }

    #[test]
    fn tc003_default_mmd_camera_maps_axes_consistently() {
        let conv = CoordinateConverter::default();
        let cam = conv.to_lucid_camera(&default_params());

        // MMD eye = (0, 0, -45) -> Lucid eye = (0, 0, +45), looking along -Z
        assert!((cam.camera_position - Vec3::new(0.0, 0.0, 45.0)).length() < 1e-5);
        assert!((cam.forward - Vec3::new(0.0, 0.0, -1.0)).length() < 1e-5);
        assert!((cam.up - Vec3::Y).length() < 1e-5);
        assert!((cam.right - Vec3::X).length() < 1e-5);

        // 仕様書 6.4 テストオブジェクトのビュー空間座標を確認
        let view = cam.view_matrix();
        let origin = view.transform_point3(CoordinateConverter::mmd_point_to_lucid(Vec3::ZERO));
        let right =
            view.transform_point3(CoordinateConverter::mmd_point_to_lucid(Vec3::new(10.0, 0.0, 0.0)));
        let up =
            view.transform_point3(CoordinateConverter::mmd_point_to_lucid(Vec3::new(0.0, 10.0, 0.0)));
        let forward =
            view.transform_point3(CoordinateConverter::mmd_point_to_lucid(Vec3::new(0.0, 0.0, 10.0)));

        // 右手系ビュー空間ではカメラ前方が -Z
        assert!((origin - Vec3::new(0.0, 0.0, -45.0)).length() < 1e-4);
        assert!((right - Vec3::new(10.0, 0.0, -45.0)).length() < 1e-4);
        assert!((up - Vec3::new(0.0, 10.0, -45.0)).length() < 1e-4);
        assert!((forward - Vec3::new(0.0, 0.0, -55.0)).length() < 1e-4);
    }

    #[test]
    fn tc004_tc005_distance_and_target_translation() {
        let conv = CoordinateConverter::default();
        let mut p = default_params();
        p.target_position = [10.0, 5.0, 20.0];
        p.distance = -30.0;

        let cam = conv.to_lucid_camera(&p);
        assert!((cam.target_position - Vec3::new(10.0, 5.0, -20.0)).length() < 1e-5);
        // MMD eye = (10, 5, 20 - 30) = (10, 5, -10) -> Lucid eye = (10, 5, +10)
        assert!((cam.camera_position - Vec3::new(10.0, 5.0, 10.0)).length() < 1e-5);
    }

    #[test]
    fn tc006_yaw_pitch_roll_rotations_preserve_orthonormality() {
        let conv = CoordinateConverter::default();

        // Yaw +90 deg: MMD eye moves from (0,0,-45) to (-45,0,0)
        let mut p_yaw = default_params();
        p_yaw.rotation = [0.0, FRAC_PI_2, 0.0];
        let cam_yaw = conv.to_lucid_camera(&p_yaw);
        assert!((cam_yaw.camera_position - Vec3::new(-45.0, 0.0, 0.0)).length() < 1e-4);
        assert!((cam_yaw.forward - Vec3::X).length() < 1e-4);

        // Roll +90 deg: up rotates in screen plane, camera position stays at (0,0,45)
        let mut p_roll = default_params();
        p_roll.rotation = [0.0, 0.0, FRAC_PI_2];
        let cam_roll = conv.to_lucid_camera(&p_roll);
        assert!((cam_roll.camera_position - Vec3::new(0.0, 0.0, 45.0)).length() < 1e-4);
        assert!(cam_roll.forward.dot(cam_roll.up).abs() < 1e-5);
        assert!(cam_roll.forward.dot(cam_roll.right).abs() < 1e-5);
        assert!(cam_roll.up.dot(cam_roll.right).abs() < 1e-5);
    }
}
