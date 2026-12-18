//! カメラの自動生成: 区間ごとの動きの型を、ビートと構造に合わせて選んでつなぎ、VMD のキーフレームにする。
//!
//! - Aメロ = ゆっくり寄る / サビ = 引いて回る（2 小節ごとにカット）/ 間奏 = 都市を横切る / ラスサビ = 大きく回り込む
//! - 歌詞の表示中はカメラの速度に上限を設ける
//! - 注視点はモデルの中心（センターボーン）を追い、モデルが画面外に出ない距離を保つ

use glam::Vec3;
use lucid_core::score::SectionKind;
use vmd_core::CameraKeyframe;

use crate::script::Script;

/// VMD の補間 24 バイト（チャンネルごとに x1, x2, y1, y2）。
fn interp(x1: u8, x2: u8, y1: u8, y2: u8) -> [u8; 24] {
    let mut v = [0u8; 24];
    for c in 0..6 {
        v[c * 4..c * 4 + 4].copy_from_slice(&[x1, x2, y1, y2]);
    }
    v
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AutoCamConfig {
    /// モデルの身長（MMD 単位）。距離の目安に使う
    pub model_height: f32,
    /// モーション 0 フレームが曲の何秒か
    pub offset: f64,
    /// 歌詞表示中の速度上限（ラジアン/秒・MMD 単位/秒）
    pub lyric_max_turn: f32,
    pub lyric_max_dolly: f32,
    pub fov: u32,
}

impl Default for AutoCamConfig {
    fn default() -> Self {
        Self {
            model_height: 20.0,
            offset: 0.0,
            lyric_max_turn: 0.22,
            lyric_max_dolly: 9.0,
            fov: 30,
        }
    }
}

/// カメラの 1 姿勢（MMD の VMD 値: 注視点・回転・距離）。
#[derive(Debug, Clone, Copy, PartialEq)]
struct Pose {
    target: Vec3,
    /// x = 俯角（正で上から見下ろす）, y = 周回角
    rot: Vec3,
    dist: f32,
}

/// 見下ろす向きの VMD X 回転の符号。P0 の座標規約（X 回転を反転して復元）では負の値で上から見下ろす
/// （`positive_pitch_looks_down_from_above` で確認）。実機比較で規約が変わってもここだけ直せばよい。
const PITCH_DOWN: f32 = -1.0;

struct Shot {
    t0: f64,
    t1: f64,
    from: Pose,
    to: Pose,
    cut_in: bool,
}

/// 区間内のショットの区切り（拍が無ければ 4 秒ごと）。
fn shot_bounds(script: &Script, start: f64, end: f64, beats_per_shot: usize) -> Vec<f64> {
    let downs: Vec<f64> = script
        .beats
        .iter()
        .filter(|b| b.0 >= start + 0.05 && b.0 < end - 0.5)
        .map(|b| b.0)
        .collect();
    let mut cuts = vec![start];
    if downs.len() >= beats_per_shot {
        cuts.extend(
            downs
                .iter()
                .copied()
                .skip(beats_per_shot)
                .step_by(beats_per_shot),
        );
    } else {
        let n = ((end - start) / 4.0).floor().max(1.0) as usize;
        cuts.extend((1..n).map(|i| start + (end - start) * i as f64 / n as f64));
    }
    cuts.retain(|&t| t < end - 0.8 || t == start);
    cuts.push(end);
    cuts
}

/// 区間の種類と何番目のショットかから、カメラの動きの型を選ぶ。
fn shot_poses(
    kind: SectionKind,
    finale: bool,
    k: usize,
    progress: (f32, f32),
    h: f32,
) -> (Pose, Pose, bool) {
    let flip = if k.is_multiple_of(2) { 1.0 } else { -1.0 };
    let full = h * 0.55;
    let upper = h * 0.78;
    let p = |ty: f32, rx: f32, ry: f32, dist: f32| Pose {
        target: Vec3::new(0.0, ty, 0.0),
        rot: Vec3::new(rx * PITCH_DOWN, ry, 0.0),
        dist: -dist,
    };
    match kind {
        _ if finale => {
            // ラスサビ: 区間全体で 1 周以上大きく回り込む（カットせずつなぐ）
            let a0 = progress.0 * std::f32::consts::TAU * 1.25;
            let a1 = progress.1 * std::f32::consts::TAU * 1.25;
            (
                p(full, 0.12, a0, h * 3.4),
                p(full, 0.22, a1, h * 2.9),
                false,
            )
        }
        SectionKind::Chorus | SectionKind::Climax => {
            // 引いて回る: 2 小節ごとに角度を変えてカット
            let base = [0.0, 0.7, -0.6, 2.4, -1.6, 1.3][k % 6];
            (
                p(full, 0.08, base, h * 2.5),
                p(full, 0.14, base + 0.5 * flip, h * 3.1),
                true,
            )
        }
        SectionKind::Verse => {
            // ゆっくり寄る
            let ry = 0.35 * flip;
            (
                p(upper * 0.95, 0.05, ry, h * 2.4),
                p(upper, 0.03, ry * 0.6, h * 1.6),
                k > 0,
            )
        }
        SectionKind::Build => (
            p(full, -0.02, 0.2 * flip, h * 2.2),
            p(full, 0.28, -0.25 * flip, h * 2.7),
            false,
        ),
        SectionKind::Bridge => (
            p(upper, 0.02, -0.4 * flip, h * 1.9),
            p(upper, 0.06, -0.1 * flip, h * 1.7),
            true,
        ),
        SectionKind::Break => {
            // 都市を横切る: 引いた低い位置から横へ流す
            let ry = 1.1 * flip;
            let mut a = p(h * 0.9, -0.12, ry, h * 6.0);
            let mut b = p(h * 0.9, -0.05, ry + 0.9 * flip, h * 6.5);
            a.target.x = -h * 2.0 * flip;
            b.target.x = h * 2.0 * flip;
            (a, b, false)
        }
        SectionKind::Intro => (
            p(full, 0.25, 0.6, h * 5.0),
            p(full, 0.1, 0.15, h * 3.0),
            false,
        ),
        SectionKind::Outro => (
            p(full, 0.1, -0.2, h * 2.8),
            p(h * 0.7, 0.45, -0.7, h * 7.0),
            false,
        ),
    }
}

/// 自動カメラを生成する。`center(frame)` はモデル中心（MMD 座標）。
pub fn generate_camera(
    script: &Script,
    cfg: &AutoCamConfig,
    center: &dyn Fn(f64) -> Vec3,
) -> Vec<CameraKeyframe> {
    let h = cfg.model_height.max(5.0);
    let mut shots: Vec<Shot> = Vec::new();
    for (si, s) in script.sections.iter().enumerate() {
        let per = match s.kind {
            SectionKind::Chorus | SectionKind::Climax if !s.finale => 8,
            SectionKind::Verse | SectionKind::Bridge => 16,
            _ => 1_000_000,
        };
        let bounds = shot_bounds(script, s.start, s.end, per);
        let span = (s.end - s.start).max(1e-3);
        for (k, w) in bounds.windows(2).enumerate() {
            let prog = (
                ((w[0] - s.start) / span) as f32,
                ((w[1] - s.start) / span) as f32,
            );
            let (mut from, mut to, cut) = shot_poses(s.kind, s.finale, k + si, prog, h);
            // 歌詞表示中は速度上限
            let dur = (w[1] - w[0]) as f32;
            let lyric_time = (0..10)
                .filter(|i| script.lyric_visible(w[0] + (w[1] - w[0]) * *i as f64 / 9.0))
                .count();
            if lyric_time >= 3 {
                let max_turn = cfg.lyric_max_turn * dur;
                let max_dolly = cfg.lyric_max_dolly * dur;
                let dr = to.rot - from.rot;
                let k_turn = (max_turn / dr.length().max(1e-6)).min(1.0);
                let dd = to.dist - from.dist;
                let k_dolly = (max_dolly / dd.abs().max(1e-6)).min(1.0);
                let dt = to.target - from.target;
                let k_pan = (max_dolly / dt.length().max(1e-6)).min(1.0);
                to.rot = from.rot + dr * k_turn;
                to.dist = from.dist + dd * k_dolly;
                to.target = from.target + dt * k_pan;
            }
            // 注視点はモデル中心を追う（横移動のぶれはならす）
            let follow = |t: f64| {
                let f = (t - cfg.offset) * 30.0;
                let c = (center(f - 10.0) + center(f) * 2.0 + center(f + 10.0)) * 0.25;
                Vec3::new(c.x, 0.0, c.z)
            };
            from.target += follow(w[0]);
            to.target += follow(w[1]);
            let cut_in = cut && shots.last().is_some();
            // つなぐショットは直前の終わりの姿勢から始める
            if !cut_in && let Some(prev) = shots.last() {
                from = prev.to;
            }
            shots.push(Shot {
                t0: w[0],
                t1: w[1],
                from,
                to,
                cut_in,
            });
        }
    }

    let frame = |t: f64| ((t - cfg.offset) * 30.0).round().max(0.0) as u32;
    let key = |f: u32, p: &Pose, ip: [u8; 24]| CameraKeyframe {
        frame_number: f,
        distance: p.dist,
        position: p.target.to_array(),
        rotation: p.rot.to_array(),
        interpolation: ip,
        view_angle: cfg.fov,
        perspective: 0,
    };
    let smooth = interp(40, 87, 10, 117);
    let linear = interp(20, 107, 20, 107);
    let mut keys: Vec<CameraKeyframe> = Vec::new();
    for (i, s) in shots.iter().enumerate() {
        let f0 = frame(s.t0);
        let f1 = frame(s.t1).max(f0 + 2);
        let ip = if s.cut_in || shots.get(i + 1).is_some_and(|n| n.cut_in) {
            smooth
        } else {
            linear
        };
        if s.cut_in {
            // 直前のフレームに前ショットの終わりを置き、隣接キーでカットにする
            if let Some(last) = keys.last_mut()
                && last.frame_number >= f0
            {
                last.frame_number = f0.saturating_sub(1);
            }
            keys.push(key(f0, &s.from, ip));
        } else if keys.is_empty() || keys.last().is_some_and(|k| k.frame_number < f0) {
            keys.push(key(f0, &s.from, ip));
        }
        keys.push(key(f1, &s.to, ip));
    }
    keys.sort_by_key(|k| k.frame_number);
    keys.dedup_by_key(|k| k.frame_number);
    keys
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::{Script, Theme, tests::synthetic_score};
    use camera_engine::CameraEngine;
    use vmd_core::{
        ParseOptions, VmdCameraMotion, encode_vmd_camera_bytes, parse_vmd_camera_bytes,
    };

    fn generated() -> Vec<CameraKeyframe> {
        let script = Script::from_score(&synthetic_score(), Theme::named("miku"));
        generate_camera(&script, &AutoCamConfig::default(), &|_| Vec3::ZERO)
    }

    #[test]
    fn positive_pitch_looks_down_from_above() {
        let kf = CameraKeyframe {
            frame_number: 0,
            distance: -45.0,
            position: [0.0, 10.0, 0.0],
            rotation: [0.3 * PITCH_DOWN, 0.0, 0.0],
            interpolation: interp(20, 107, 20, 107),
            view_angle: 30,
            perspective: 0,
        };
        let bytes = encode_vmd_camera_bytes(&[kf]);
        let m = parse_vmd_camera_bytes(&bytes, ParseOptions::default()).unwrap();
        let cam = CameraEngine::default()
            .evaluate_frame(&m, 0, 1920, 1080)
            .unwrap();
        assert!(
            cam.state.camera_position.y > 10.0 + 5.0,
            "{:?}",
            cam.state.camera_position
        );
        // MMD の既定どおりモデルの正面（Lucid の +Z 側）から見る
        assert!(cam.state.camera_position.z > 0.0);
    }

    #[test]
    fn auto_camera_covers_song_with_cuts_in_chorus() {
        let keys = generated();
        assert!(keys.len() > 10);
        assert!(
            keys.windows(2)
                .all(|w| w[0].frame_number < w[1].frame_number)
        );
        let last = keys.last().unwrap().frame_number;
        assert!((2390..=2401).contains(&last), "{last}");
        // 1 フレーム差の隣接キー = カット がサビ (32..48 秒) にある
        let cuts = keys
            .windows(2)
            .filter(|w| w[1].frame_number - w[0].frame_number == 1)
            .map(|w| w[1].frame_number)
            .collect::<Vec<_>>();
        assert!(cuts.iter().any(|&f| (960..1440).contains(&f)), "{cuts:?}");
        for k in &keys {
            assert!(k.distance < 0.0 && k.distance.is_finite());
        }
    }

    #[test]
    fn auto_camera_vmd_roundtrip_matches() {
        let keys = generated();
        let bytes = encode_vmd_camera_bytes(&keys);
        let back = parse_vmd_camera_bytes(&bytes, ParseOptions::default()).unwrap();
        assert_eq!(back.keyframes, keys);
        let orig = VmdCameraMotion {
            keyframes: keys.clone(),
            ..back.clone()
        };
        let engine = CameraEngine::default();
        let last = keys.last().unwrap().frame_number;
        for f in (0..=last).step_by(7) {
            let a = engine.evaluate_frame(&orig, f, 1920, 1080).unwrap();
            let b = engine.evaluate_frame(&back, f, 1920, 1080).unwrap();
            assert!((a.state.camera_position - b.state.camera_position).length() < 1e-4);
            assert!(a.view_proj.abs_diff_eq(b.view_proj, 1e-5));
        }
    }
}
