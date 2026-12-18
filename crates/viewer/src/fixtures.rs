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
        64, 63, 0, 127, // X: S字イーズインアウト
        100, 127, 0, 20, // Y: 強いイーズイン
        0, 27, 107, 127, // Z: 強いイーズアウト
        80, 47, 0, 127, // Rot: S字
        90, 37, 10, 117, // Dist: S字
        64, 63, 0, 127, // FOV: S字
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

/// 第二段階の動作確認用デモ一式（権利問題の無い合成素材）: 棒人形 PMX・ダンス VMD・合成曲 WAV・LRC・プロジェクト。
pub fn write_stage_demo(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    fs::create_dir_all(dir)?;
    let mut out = Vec::new();
    let mut put = |name: &str, bytes: Vec<u8>| -> std::io::Result<()> {
        let p = dir.join(name);
        fs::write(&p, bytes)?;
        out.push(p);
        Ok(())
    };
    put("test_figure.pmx", model_engine::writer::test_figure_pmx())?;
    put(
        "test_dance.vmd",
        model_engine::writer::encode_vmd_motion(&model_engine::writer::test_dance_motion_beats(96)),
    )?;
    put("test_song.wav", synth_song())?;
    put(
        "test_song.lrc",
        "[00:08.00]光の街に 立つ\n[00:12.00]まだ見ぬ 明日へ\n[00:16.00]響け この声よ\n[00:20.00]世界に 届け\n[00:32.00]もう一度 歌おう\n[00:38.00]Lucid Stage\n[00:44.00]\n".as_bytes().to_vec(),
    )?;
    put(
        "demo.toml",
        "[song]\naudio = \"test_song.wav\"\nlrc = \"test_song.lrc\"\n\n[model]\npmx = \"test_figure.pmx\"\nmotion = [\"test_dance.vmd\"]\n\n[camera]\nauto = true\n\n[look]\ntheme = \"miku\"\n\n[lyrics]\nmode = \"on\"\n\n[export]\nout = \"output/demo.mp4\"\n"
            .as_bytes()
            .to_vec(),
    )?;
    Ok(out)
}

/// 48 秒・120 BPM の合成曲（イントロ / Aメロ / サビ / 間奏 / ラスサビ / アウトロ）を 16 bit WAV で作る。
fn synth_song() -> Vec<u8> {
    let rate = 44_100u32;
    let secs = 48.0f32;
    let n = (rate as f32 * secs) as usize;
    let mut pcm = vec![0f32; n];
    let beat = 0.5f32;
    let chords = [
        [220.0, 277.18, 329.63],
        [196.0, 246.94, 293.66],
        [174.61, 220.0, 261.63],
        [196.0, 246.94, 293.66],
    ];
    for (i, v) in pcm.iter_mut().enumerate() {
        let t = i as f32 / rate as f32;
        let (pad, drums, lead) = match t {
            t if t < 8.0 => (0.25, 0.0, 0.0),
            t if t < 16.0 => (0.3, 0.6, 0.0),
            t if t < 24.0 => (0.45, 1.0, 0.5),
            t if t < 32.0 => (0.18, 0.0, 0.0),
            t if t < 44.0 => (0.5, 1.0, 0.7),
            _ => (0.2, 0.0, 0.0),
        };
        let bar = ((t / (beat * 4.0)) as usize) % 4;
        let c = chords[bar];
        let mut s: f32 = c
            .iter()
            .map(|f| (t * f * std::f32::consts::TAU).sin())
            .sum::<f32>()
            * pad
            * 0.12;
        if lead > 0.0 {
            // ノコギリ波の主旋律
            let f = c[(t / beat) as usize % 3] * 2.0;
            s += ((t * f).fract() * 2.0 - 1.0) * lead * 0.08;
        }
        let tb = t % beat;
        if drums > 0.0 {
            s += (tb * 55.0 * std::f32::consts::TAU * (1.0 - tb * 3.0)).sin()
                * (-tb * 18.0).exp()
                * drums
                * 0.6;
            let ts = (t + beat) % (beat * 2.0);
            let noise = ((i as u32).wrapping_mul(2_654_435_761) >> 16) as f32 / 32768.0 - 1.0;
            s += noise * (-ts * 25.0).exp() * drums * 0.25;
        }
        *v = s.clamp(-1.0, 1.0);
    }
    let mut o = Vec::with_capacity(44 + n * 2);
    let data_len = (n * 2) as u32;
    o.extend(b"RIFF");
    o.extend((36 + data_len).to_le_bytes());
    o.extend(b"WAVEfmt ");
    o.extend(16u32.to_le_bytes());
    o.extend(1u16.to_le_bytes());
    o.extend(1u16.to_le_bytes());
    o.extend(rate.to_le_bytes());
    o.extend((rate * 2).to_le_bytes());
    o.extend(2u16.to_le_bytes());
    o.extend(16u16.to_le_bytes());
    o.extend(b"data");
    o.extend(data_len.to_le_bytes());
    for v in pcm {
        o.extend(((v * 32767.0) as i16).to_le_bytes());
    }
    o
}
