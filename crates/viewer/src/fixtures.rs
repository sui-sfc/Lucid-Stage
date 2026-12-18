//! 仕様書 10.3 節の検証用テストカメラ VMD（Test A〜E）フィクスチャ生成。

use std::fs;
use std::path::{Path, PathBuf};

use vmd_core::{CameraKeyframe, LINEAR_INTERPOLATION, encode_vmd_camera_bytes};

/// Test A: 固定カメラ（移動なし、回転なし、FOV 30° 固定）。
pub fn test_a_fixed() -> Vec<CameraKeyframe> {
    vec![
        CameraKeyframe {
            frame_number: 0,
            distance: -45.0,
            position: [0.0, 10.0, 0.0],
            rotation: [0.0, 0.0, 0.0],
            interpolation: LINEAR_INTERPOLATION,
            view_angle: 30,
            perspective: 0,
        },
        CameraKeyframe {
            frame_number: 60,
            distance: -45.0,
            position: [0.0, 10.0, 0.0],
            rotation: [0.0, 0.0, 0.0],
            interpolation: LINEAR_INTERPOLATION,
            view_angle: 30,
            perspective: 0,
        },
    ]
}

/// Test B: 前後移動（カメラ距離変更、注視点固定）。
pub fn test_b_dolly() -> Vec<CameraKeyframe> {
    vec![
        CameraKeyframe {
            frame_number: 0,
            distance: -45.0,
            position: [0.0, 5.0, 0.0],
            rotation: [0.0, 0.0, 0.0],
            interpolation: LINEAR_INTERPOLATION,
            view_angle: 30,
            perspective: 0,
        },
        CameraKeyframe {
            frame_number: 30,
            distance: -18.0,
            position: [0.0, 5.0, 0.0],
            rotation: [0.0, 0.0, 0.0],
            interpolation: LINEAR_INTERPOLATION,
            view_angle: 30,
            perspective: 0,
        },
        CameraKeyframe {
            frame_number: 60,
            distance: -75.0,
            position: [0.0, 5.0, 0.0],
            rotation: [0.0, 0.0, 0.0],
            interpolation: LINEAR_INTERPOLATION,
            view_angle: 30,
            perspective: 0,
        },
    ]
}

/// Test C: 左右移動（X 方向移動、注視点変化）。
pub fn test_c_pan_x() -> Vec<CameraKeyframe> {
    vec![
        CameraKeyframe {
            frame_number: 0,
            distance: -45.0,
            position: [-20.0, 5.0, 0.0],
            rotation: [0.0, 0.0, 0.0],
            interpolation: LINEAR_INTERPOLATION,
            view_angle: 30,
            perspective: 0,
        },
        CameraKeyframe {
            frame_number: 60,
            distance: -45.0,
            position: [20.0, 5.0, 0.0],
            rotation: [0.0, 0.0, 0.0],
            interpolation: LINEAR_INTERPOLATION,
            view_angle: 30,
            perspective: 0,
        },
    ]
}

/// Test D: 回転（Yaw → Pitch → Roll の順で検証）。
pub fn test_d_rotation() -> Vec<CameraKeyframe> {
    let deg = |d: f32| d.to_radians();
    vec![
        CameraKeyframe {
            frame_number: 0,
            distance: -45.0,
            position: [0.0, 5.0, 0.0],
            rotation: [0.0, 0.0, 0.0],
            interpolation: LINEAR_INTERPOLATION,
            view_angle: 30,
            perspective: 0,
        },
        // Yaw +45 deg
        CameraKeyframe {
            frame_number: 30,
            distance: -45.0,
            position: [0.0, 5.0, 0.0],
            rotation: [0.0, deg(45.0), 0.0],
            interpolation: LINEAR_INTERPOLATION,
            view_angle: 30,
            perspective: 0,
        },
        // Pitch +25 deg (VMD rot.x)
        CameraKeyframe {
            frame_number: 60,
            distance: -45.0,
            position: [0.0, 5.0, 0.0],
            rotation: [deg(25.0), deg(45.0), 0.0],
            interpolation: LINEAR_INTERPOLATION,
            view_angle: 30,
            perspective: 0,
        },
        // Roll +30 deg
        CameraKeyframe {
            frame_number: 90,
            distance: -45.0,
            position: [0.0, 5.0, 0.0],
            rotation: [deg(25.0), deg(45.0), deg(30.0)],
            interpolation: LINEAR_INTERPOLATION,
            view_angle: 30,
            perspective: 0,
        },
    ]
}

/// Test E: 複合移動（XYZ 移動、XYZ 回転、距離変化、FOV 変化、非線形ベジェ補間、Perspective 切替）。
pub fn test_e_composite() -> Vec<CameraKeyframe> {
    let deg = |d: f32| d.to_radians();
    // チャンネルごとに異なる非線形ベジェ曲線を設定
    let ease_in_out: [u8; 24] = [
        64, 63, 0, 127,   // X: S字イーズインアウト
        100, 127, 0, 20,  // Y: 強いイーズイン
        0, 27, 107, 127,  // Z: 強いイーズアウト
        80, 47, 0, 127,   // Rot: S字
        90, 37, 10, 117,  // Dist: S字
        64, 63, 0, 127,   // FOV: S字
    ];
    vec![
        CameraKeyframe {
            frame_number: 0,
            distance: -50.0,
            position: [-10.0, 4.0, -5.0],
            rotation: [deg(-10.0), deg(-30.0), deg(-5.0)],
            interpolation: LINEAR_INTERPOLATION,
            view_angle: 30,
            perspective: 0,
        },
        CameraKeyframe {
            frame_number: 60,
            distance: -25.0,
            position: [10.0, 14.0, 10.0],
            rotation: [deg(15.0), deg(35.0), deg(12.0)],
            interpolation: ease_in_out,
            view_angle: 55,
            perspective: 0,
        },
        CameraKeyframe {
            frame_number: 90,
            distance: -45.0,
            position: [0.0, 8.0, 0.0],
            rotation: [0.0, 0.0, 0.0],
            interpolation: LINEAR_INTERPOLATION,
            view_angle: 30,
            perspective: 1, // 平行投影の検証
        },
    ]
}

/// Test A〜E の 5 つの VMD フィクスチャを指定ディレクトリへ書き出す。
pub fn write_all_fixtures(output_dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    fs::create_dir_all(output_dir)?;
    let suites: [(&str, Vec<CameraKeyframe>); 5] = [
        ("test_a_fixed.vmd", test_a_fixed()),
        ("test_b_dolly.vmd", test_b_dolly()),
        ("test_c_pan_x.vmd", test_c_pan_x()),
        ("test_d_rotation.vmd", test_d_rotation()),
        ("test_e_composite.vmd", test_e_composite()),
    ];
    let mut written = Vec::with_capacity(suites.len());
    for (filename, keyframes) in suites {
        let path = output_dir.join(filename);
        let bytes = encode_vmd_camera_bytes(&keyframes);
        fs::write(&path, bytes)?;
        written.push(path);
    }
    Ok(written)
}
