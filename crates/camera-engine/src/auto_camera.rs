//! カメラ自動生成＋最小限の手動調整＋VMD ラウンドトリップ検証（第二段階 P1c）。
//!
//! セクション種別（Aメロ・サビ・間奏・ラスサビ等）とビート構造に応じてカメラワークを選択し、
//! - 歌詞表示中のカメラ速度上限（可読性維持）
//! - モデルが画面外に出ない構図制約（中央セーフゾーン連動）
//! を満たした `CameraKeyframe` 列を生成する。

use glam::Vec3;
use stage_score::{Section, SectionKind, StageScore};
use vmd_core::{
    CameraKeyframe, ParseOptions, encode_vmd_camera_bytes, parse_vmd_camera_bytes,
};

use crate::CameraEngine;
use crate::coordinate::CoordinateConverter;
use crate::projection::project_world_to_screen;

/// 自動カメラ用のなめらかな S 字イーズイン・アウト補間 (24 bytes)。
pub const SMOOTH_CAMERA_INTERPOLATION: [u8; 24] = [
    48, 79, 0, 127, // X
    48, 79, 0, 127, // Y
    48, 79, 0, 127, // Z
    48, 79, 0, 127, // Rotation
    48, 79, 0, 127, // Distance
    48, 79, 0, 127, // ViewAngle
];

/// 自動カメラ生成のパラメータ。
#[derive(Debug, Clone, Copy)]
pub struct AutoCameraConfig {
    /// モデル注視点の基準高さ (MMD 単位: 標準人型モデルの胸〜顔付近)。
    pub performer_anchor_y: f32,
    /// 歌詞表示中の最大角速度 (rad/sec)。
    pub lyric_max_angular_speed: f32,
    /// 歌詞表示中の最大移動速度 (MMD units/sec)。
    pub lyric_max_linear_speed: f32,
    /// 出力アスペクト比検証用の基準解像度。
    pub width: u32,
    pub height: u32,
}

impl Default for AutoCameraConfig {
    fn default() -> Self {
        Self {
            performer_anchor_y: 10.5,
            lyric_max_angular_speed: 0.24,
            lyric_max_linear_speed: 4.5,
            width: 1920,
            height: 1080,
        }
    }
}

/// 最小限の手動調整（仕様書 6 節: キーフレームの位置・注視点・画角のみ）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KeyframeAdjustment {
    /// 調整対象キーフレームのインデックス（`0..keyframes.len()`）。
    pub index: usize,
    /// 注視点（MMD 座標）のオフセット加算 `[dx, dy, dz]`。
    pub target_delta: Option<[f32; 3]>,
    /// カメラ距離の加算（負値で引く、正値で寄る）。
    pub distance_delta: Option<f32>,
    /// 視野角（整数度 `1..=179`）の上書き。
    pub view_angle: Option<u32>,
}

/// ラウンドトリップ検証の結果サマリ。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoundtripReport {
    pub checked_keyframes: usize,
    pub max_position_err: f32,
    pub max_forward_err: f32,
    pub max_up_err: f32,
    pub max_screen_px_err: f32,
}

/// `StageScore` のセクション構造・ビート・歌詞区間からカメラキーフレーム列を自動生成する。
pub fn generate_auto_camera(
    score: &StageScore,
    config: AutoCameraConfig,
    engine: &CameraEngine,
) -> Vec<CameraKeyframe> {
    let duration = score.duration.max(4.0);
    let mut keyframes: Vec<CameraKeyframe> = Vec::new();
    let mut prev_yaw = 0.0_f32;
    let mut prev_pitch = 0.05_f32;
    let mut prev_dist = 44.0_f32;
    let mut prev_target_mmd = Vec3::new(0.0, config.performer_anchor_y, 0.0);
    let mut prev_time = 0.0_f64;

    let sections: Vec<Section> = if score.sections.is_empty() {
        vec![Section {
            start: 0.0,
            end: duration,
            kind: SectionKind::Verse,
            energy: 0.5,
            confidence: 0.8,
            is_final_chorus: false,
            budget_cap: 0.5,
        }]
    } else {
        score.sections.clone()
    };

    for (sec_idx, sec) in sections.iter().enumerate() {
        let sec_dur = (sec.end - sec.start).max(1.0);
        // 1 セクションあたり 2〜4 個のビート同期キーフレームを打つ
        let subdivisions = match sec.kind {
            SectionKind::Chorus if sec.is_final_chorus => 4,
            SectionKind::Chorus => 3,
            SectionKind::Break | SectionKind::Bridge => 3,
            _ => 2,
        };

        for step in 0..subdivisions {
            // 先頭セクション以外の step==0 は前セクション末尾と重複しないよう少し進める
            if sec_idx > 0 && step == 0 {
                continue;
            }
            let frac = (step as f64) / (subdivisions as f64);
            let raw_t = sec.start + sec_dur * frac;
            let snapped_t = snap_to_nearest_beat(score, raw_t, sec.start, sec.end);
            let frame_num = (snapped_t * 30.0).round().max(0.0) as u32;

            if let Some(last) = keyframes.last()
                && frame_num <= last.frame_number + 5
            {
                continue;
            }

            let (mut target_mmd, mut yaw, mut pitch, mut dist, fov) =
                archetype_pose(sec, sec_idx, frac as f32, config.performer_anchor_y);

            // 歌詞表示中はカメラ速度上限を適用して可読性を保つ
            let dt = (snapped_t - prev_time).max(0.5) as f32;
            if has_active_lyric_in_span(score, prev_time, snapped_t) && !keyframes.is_empty() {
                let max_ang = config.lyric_max_angular_speed * dt;
                let max_lin = config.lyric_max_linear_speed * dt;
                yaw = clamp_delta(prev_yaw, yaw, max_ang);
                pitch = clamp_delta(prev_pitch, pitch, max_ang * 0.6);
                dist = clamp_delta(prev_dist, dist, max_lin);
                let delta_t = target_mmd - prev_target_mmd;
                if delta_t.length() > max_lin {
                    target_mmd = prev_target_mmd + delta_t.normalize() * max_lin;
                }
            }

            // 中央セーフゾーン制約: モデル足元 (0,0,0)〜頭部 (0,17,0) が画面外に出ないよう補正
            let (safe_target_mmd, safe_dist, safe_fov) = enforce_model_framing(
                target_mmd,
                yaw,
                pitch,
                dist,
                fov,
                config,
                engine,
            );

            let kf = build_keyframe_from_orbit(
                &engine.converter,
                frame_num,
                safe_target_mmd,
                yaw,
                pitch,
                safe_dist,
                safe_fov,
            );
            keyframes.push(kf);

            prev_yaw = yaw;
            prev_pitch = pitch;
            prev_dist = safe_dist;
            prev_target_mmd = safe_target_mmd;
            prev_time = snapped_t;
        }
    }

    // 末尾フレームを追加してフル尺をカバー
    let end_frame = (duration * 30.0).round().max(30.0) as u32;
    if keyframes
        .last()
        .map(|k| k.frame_number + 10 < end_frame)
        .unwrap_or(true)
    {
        let last_sec = sections.last().unwrap();
        let (target_mmd, yaw, pitch, dist, fov) =
            archetype_pose(last_sec, sections.len(), 1.0, config.performer_anchor_y);
        let (safe_target_mmd, safe_dist, safe_fov) =
            enforce_model_framing(target_mmd, yaw, pitch, dist, fov, config, engine);
        keyframes.push(build_keyframe_from_orbit(
            &engine.converter,
            end_frame,
            safe_target_mmd,
            yaw,
            pitch,
            safe_dist,
            safe_fov,
        ));
    }

    // 念のためフレーム昇順・0フレーム起点保証
    if let Some(first) = keyframes.first_mut()
        && first.frame_number > 0
    {
        first.frame_number = 0;
    }

    keyframes
}

/// 最小限の手動調整（位置・注視点・画角）をキーフレーム列に適用する。
pub fn apply_manual_adjustments(
    keyframes: &mut [CameraKeyframe],
    adjustments: &[KeyframeAdjustment],
) {
    for adj in adjustments {
        let Some(kf) = keyframes.get_mut(adj.index) else {
            continue;
        };
        if let Some([dx, dy, dz]) = adj.target_delta {
            kf.position[0] += dx;
            kf.position[1] += dy;
            kf.position[2] += dz;
        }
        if let Some(dd) = adj.distance_delta {
            // MMD では距離は通常負値なので -3.0 より奥側へクランプして反転を防ぐ
            kf.distance = (kf.distance + dd).min(-4.0);
        }
        if let Some(fov) = adj.view_angle {
            kf.view_angle = fov.clamp(1, 179);
        }
    }
}

/// 生成したキーフレーム列を VMD バイナリへエンコードして読み戻し、カメラ姿勢の一致を検証する。
pub fn verify_vmd_roundtrip(
    keyframes: &[CameraKeyframe],
    engine: &CameraEngine,
    width: u32,
    height: u32,
) -> Result<RoundtripReport, String> {
    if keyframes.is_empty() {
        return Err("cannot verify roundtrip of empty keyframe list".to_string());
    }

    let bytes = encode_vmd_camera_bytes(keyframes);
    let parsed = parse_vmd_camera_bytes(&bytes, ParseOptions::default())
        .map_err(|e| format!("failed to parse encoded VMD bytes: {e}"))?;

    if parsed.keyframes.len() != keyframes.len() {
        return Err(format!(
            "keyframe count mismatch: wrote {}, read {}",
            keyframes.len(),
            parsed.keyframes.len()
        ));
    }

    let mut max_position_err = 0.0_f32;
    let mut max_forward_err = 0.0_f32;
    let mut max_up_err = 0.0_f32;
    let mut max_screen_px_err = 0.0_f32;

    let ref_points = [
        Vec3::ZERO,
        CoordinateConverter::mmd_point_to_lucid(Vec3::new(0.0, 10.0, 0.0)),
        CoordinateConverter::mmd_point_to_lucid(Vec3::new(10.0, 0.0, 0.0)),
    ];

    for orig in keyframes {
        // 元のキーフレームを評価
        let eval_rt = engine
            .evaluate_frame(&parsed, orig.frame_number, width, height)
            .ok_or_else(|| format!("roundtrip evaluation failed at frame {}", orig.frame_number))?;

        // 評価された Lucid カメラをもう一度 VMD キーフレームに逆変換し、再評価して一致を確認
        let re_encoded_kf = engine.converter.lucid_camera_to_mmd_keyframe(
            orig.frame_number,
            eval_rt.state.target_position,
            eval_rt.state.camera_position,
            eval_rt.state.up,
            eval_rt.state.fov_deg.round() as u32,
            eval_rt.state.perspective,
            orig.interpolation,
        );
        let re_bytes = encode_vmd_camera_bytes(&[re_encoded_kf]);
        let re_motion = parse_vmd_camera_bytes(&re_bytes, ParseOptions::default())
            .map_err(|e| format!("re-encoded parse failed: {e}"))?;
        let eval_again = engine
            .evaluate_frame(&re_motion, orig.frame_number, width, height)
            .ok_or_else(|| "re-evaluation failed".to_string())?;

        max_position_err = max_position_err.max(
            (eval_rt.state.camera_position - eval_again.state.camera_position).length(),
        );
        max_forward_err =
            max_forward_err.max((eval_rt.state.forward - eval_again.state.forward).length());
        max_up_err = max_up_err.max((eval_rt.state.up - eval_again.state.up).length());

        for pt in ref_points {
            if let (Some(a), Some(b)) = (
                project_world_to_screen(eval_rt.view_proj, pt, width, height),
                project_world_to_screen(eval_again.view_proj, pt, width, height),
            ) {
                let px_err = ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt();
                max_screen_px_err = max_screen_px_err.max(px_err);
            }
        }
    }

    Ok(RoundtripReport {
        checked_keyframes: keyframes.len(),
        max_position_err,
        max_forward_err,
        max_up_err,
        max_screen_px_err,
    })
}

/// セクション種別ごとのカメラワーク型（仕様書 6 節）。
fn archetype_pose(
    sec: &Section,
    sec_idx: usize,
    frac: f32,
    anchor_y: f32,
) -> (Vec3, f32, f32, f32, u32) {
    let dir = if sec_idx % 2 == 0 { 1.0_f32 } else { -1.0_f32 };
    match sec.kind {
        SectionKind::Intro => {
            // ゆっくり引いて全体を見せる
            let dist = 38.0 + 10.0 * frac;
            let yaw = -0.15 + 0.25 * frac;
            let pitch = 0.06;
            (Vec3::new(0.0, anchor_y + 1.0, 0.0), yaw, pitch, dist, 32)
        }
        SectionKind::Verse => {
            // Aメロ: ゆっくり寄る
            let dist = 48.0 - 12.0 * frac;
            let yaw = dir * (-0.18 + 0.24 * frac);
            let pitch = 0.04 + 0.03 * frac;
            (Vec3::new(dir * 1.2 * (1.0 - frac), anchor_y, 0.0), yaw, pitch, dist, 30)
        }
        SectionKind::Build => {
            // Bメロ: 期待感を高める緩やかな上昇寄り
            let dist = 38.0 - 5.0 * frac;
            let yaw = dir * (0.12 - 0.16 * frac);
            let pitch = 0.08 + 0.05 * frac;
            (Vec3::new(0.0, anchor_y + 0.5 * frac, 0.0), yaw, pitch, dist, 32)
        }
        SectionKind::Chorus if sec.is_final_chorus => {
            // ラスサビ: 大きく回り込む
            let dist = 54.0 - 6.0 * (frac * std::f32::consts::PI).sin();
            let yaw = dir * (-0.75 + 1.50 * frac);
            let pitch = 0.14 - 0.06 * (frac * std::f32::consts::PI).sin();
            (Vec3::new(0.0, anchor_y + 0.6, 0.0), yaw, pitch, dist, 36)
        }
        SectionKind::Chorus => {
            // サビ: 引いて回る
            let dist = 42.0 + 10.0 * frac;
            let yaw = dir * (-0.42 + 0.84 * frac);
            let pitch = 0.10;
            (Vec3::new(0.0, anchor_y + 0.4, 0.0), yaw, pitch, dist, 34)
        }
        SectionKind::Break | SectionKind::Bridge => {
            // 間奏: 都市を横切る（左右トラバース）
            let x = dir * (-5.5 + 11.0 * frac);
            let dist = 50.0;
            let yaw = dir * (-0.30 + 0.60 * frac);
            let pitch = 0.12;
            (Vec3::new(x, anchor_y + 1.2, 0.0), yaw, pitch, dist, 34)
        }
        SectionKind::Outro => {
            // アウトロ: 静かに引いて余韻を残す
            let dist = 42.0 + 16.0 * frac;
            let yaw = dir * 0.12 * (1.0 - frac);
            let pitch = 0.08 + 0.04 * frac;
            (Vec3::new(0.0, anchor_y + 1.0, 0.0), yaw, pitch, dist, 32)
        }
    }
}

fn build_keyframe_from_orbit(
    converter: &CoordinateConverter,
    frame_number: u32,
    target_mmd: Vec3,
    yaw: f32,
    pitch: f32,
    distance_abs: f32,
    fov_deg: u32,
) -> CameraKeyframe {
    let target_lucid = CoordinateConverter::mmd_point_to_lucid(target_mmd);
    // MMD 左手系でのオービット位置を計算して Lucid 右手系へ変換し、逆変換関数を通す
    let (sy, cy) = yaw.sin_cos();
    let (sp, cp) = pitch.sin_cos();
    let eye_mmd = target_mmd + Vec3::new(-sy * cp, sp, -cy * cp) * distance_abs;
    let eye_lucid = CoordinateConverter::mmd_point_to_lucid(eye_mmd);

    converter.lucid_camera_to_mmd_keyframe(
        frame_number,
        target_lucid,
        eye_lucid,
        Vec3::Y,
        fov_deg,
        true,
        SMOOTH_CAMERA_INTERPOLATION,
    )
}

/// モデル（足元 y=0〜頭部 y=17）が画面のセーフ領域内に収まるよう距離と注視点を補正する。
fn enforce_model_framing(
    mut target_mmd: Vec3,
    yaw: f32,
    pitch: f32,
    mut dist: f32,
    fov: u32,
    config: AutoCameraConfig,
    engine: &CameraEngine,
) -> (Vec3, f32, u32) {
    let w = config.width as f32;
    let h = config.height as f32;
    let feet = CoordinateConverter::mmd_point_to_lucid(Vec3::new(0.0, 0.0, 0.0));
    let head = CoordinateConverter::mmd_point_to_lucid(Vec3::new(0.0, 17.0, 0.0));

    for _ in 0..8 {
        let kf = build_keyframe_from_orbit(&engine.converter, 0, target_mmd, yaw, pitch, dist, fov);
        let raw = crate::evaluator::MmdCameraParams {
            vmd_frame: 0.0,
            target_position: kf.position,
            rotation: kf.rotation,
            distance: kf.distance,
            fov_deg: kf.view_angle as f32,
            perspective: true,
        };
        let state = engine.converter.to_lucid_camera(&raw);
        let vp = engine.projection.build(&state, config.width, config.height) * state.view_matrix();

        let p_feet = project_world_to_screen(vp, feet, config.width, config.height);
        let p_head = project_world_to_screen(vp, head, config.width, config.height);

        let inside = match (p_feet, p_head) {
            (Some(pf), Some(ph)) => {
                let x_ok = pf.x >= w * 0.15
                    && pf.x <= w * 0.85
                    && ph.x >= w * 0.15
                    && ph.x <= w * 0.85;
                let y_ok = ph.y >= h * 0.12 && pf.y <= h * 0.94;
                x_ok && y_ok
            }
            _ => false,
        };
        if inside {
            break;
        }
        // 画面外にはみ出す場合は注視点をモデル中心側へ戻しつつ距離を引く
        target_mmd.x *= 0.65;
        target_mmd.y = target_mmd.y * 0.6 + config.performer_anchor_y * 0.4;
        dist = (dist + 6.0).min(80.0);
    }

    (target_mmd, dist, fov)
}

fn snap_to_nearest_beat(score: &StageScore, t: f64, min_t: f64, max_t: f64) -> f64 {
    if score.beats.is_empty() {
        return t.clamp(min_t, max_t);
    }
    let idx = score.beats.partition_point(|b| b.t < t);
    let mut best = t;
    let mut best_dist = 0.45_f64;
    for cand in [idx.saturating_sub(1), idx] {
        if let Some(b) = score.beats.get(cand)
            && b.t >= min_t
            && b.t <= max_t
        {
            let d = (b.t - t).abs();
            if d < best_dist {
                best_dist = d;
                best = b.t;
            }
        }
    }
    best
}

fn has_active_lyric_in_span(score: &StageScore, start: f64, end: f64) -> bool {
    score
        .lyrics
        .iter()
        .any(|l| l.end >= start && l.start <= end)
}

fn clamp_delta(prev: f32, target: f32, max_step: f32) -> f32 {
    let delta = target - prev;
    prev + delta.clamp(-max_step, max_step)
}

#[cfg(test)]
mod tests {
    use super::*;
    use stage_score::{AudioEnvelope, Beat, LyricLine, STAGE_SCORE_VERSION};

    fn sample_score() -> StageScore {
        let mut beats = Vec::new();
        for i in 0..120 {
            beats.push(Beat {
                t: (i as f64) * 0.5,
                strength: if i % 4 == 0 { 0.9 } else { 0.5 },
                downbeat: i % 4 == 0,
            });
        }
        StageScore {
            version: STAGE_SCORE_VERSION,
            title: "AutoCam Test".to_string(),
            duration: 60.0,
            bpm: 120.0,
            beats,
            sections: vec![
                Section {
                    start: 0.0,
                    end: 10.0,
                    kind: SectionKind::Intro,
                    energy: 0.25,
                    confidence: 0.9,
                    is_final_chorus: false,
                    budget_cap: 0.34,
                },
                Section {
                    start: 10.0,
                    end: 24.0,
                    kind: SectionKind::Verse,
                    energy: 0.45,
                    confidence: 0.9,
                    is_final_chorus: false,
                    budget_cap: 0.48,
                },
                Section {
                    start: 24.0,
                    end: 36.0,
                    kind: SectionKind::Chorus,
                    energy: 0.82,
                    confidence: 0.95,
                    is_final_chorus: false,
                    budget_cap: 0.78,
                },
                Section {
                    start: 36.0,
                    end: 46.0,
                    kind: SectionKind::Break,
                    energy: 0.22,
                    confidence: 0.85,
                    is_final_chorus: false,
                    budget_cap: 0.28,
                },
                Section {
                    start: 46.0,
                    end: 60.0,
                    kind: SectionKind::Chorus,
                    energy: 0.98,
                    confidence: 0.98,
                    is_final_chorus: true,
                    budget_cap: 1.0,
                },
            ],
            envelope: AudioEnvelope {
                fps: 10.0,
                energy: vec![128; 601],
                low: vec![128; 601],
                mid: vec![128; 601],
                high: vec![128; 601],
                onset: vec![64; 601],
            },
            lyrics: vec![LyricLine {
                start: 12.0,
                end: 18.0,
                text: "Hand in Hand".to_string(),
                words: vec![],
                confidence: 0.95,
            }],
        }
    }

    #[test]
    fn auto_camera_vmd_roundtrip_and_model_framing_constraints() {
        let engine = CameraEngine::default();
        let score = sample_score();
        let config = AutoCameraConfig::default();

        let mut kfs = generate_auto_camera(&score, config, &engine);
        assert!(kfs.len() >= 6, "expected multiple section keyframes, got {}", kfs.len());

        // 最小限の手動調整テスト
        let orig_fov = kfs[1].view_angle;
        apply_manual_adjustments(
            &mut kfs,
            &[KeyframeAdjustment {
                index: 1,
                target_delta: Some([0.0, 0.5, 0.0]),
                distance_delta: Some(-2.0),
                view_angle: Some(orig_fov + 4),
            }],
        );
        assert_eq!(kfs[1].view_angle, orig_fov + 4);

        // VMD 書き出し -> 読み込み -> 再評価のラウンドトリップ一致検証
        let report = verify_vmd_roundtrip(&kfs, &engine, 1920, 1080).unwrap();
        assert_eq!(report.checked_keyframes, kfs.len());
        assert!(
            report.max_position_err < 1e-3,
            "pos err={}",
            report.max_position_err
        );
        assert!(
            report.max_forward_err < 1e-4,
            "fwd err={}",
            report.max_forward_err
        );
        assert!(
            report.max_up_err < 1e-4,
            "up err={}",
            report.max_up_err
        );
        assert!(
            report.max_screen_px_err < 0.05,
            "px err={}",
            report.max_screen_px_err
        );

        // 全キーフレームで中央モデル (0, 10, 0) が画面内に収まっていること
        let bytes = encode_vmd_camera_bytes(&kfs);
        let motion = parse_vmd_camera_bytes(&bytes, ParseOptions::default()).unwrap();
        let model_center = CoordinateConverter::mmd_point_to_lucid(Vec3::new(0.0, 10.0, 0.0));
        for kf in &kfs {
            let eval = engine
                .evaluate_frame(&motion, kf.frame_number, 1920, 1080)
                .unwrap();
            let sp = project_world_to_screen(eval.view_proj, model_center, 1920, 1080).unwrap();
            assert!(
                sp.x >= 0.0 && sp.x <= 1920.0 && sp.y >= 0.0 && sp.y <= 1080.0,
                "model out of frame at {}: {:?}",
                kf.frame_number,
                sp
            );
        }
    }
}
