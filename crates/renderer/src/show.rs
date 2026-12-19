//! Lucid 本体の街 (`lucid-city`) を曲の Visual Score で動かし、MMD カメラで撮る。
//!
//! 街の座標は Lucid の単位 (1 ≒ 10 m)。ステージ (MMD 単位, Lucid 右手系) は
//! `city = lucid_rh * MMD_TO_CITY + site` で街に置く。`site` は、背後 (-Z) に高層ビル群が
//! 見える静かな場所を街から探して決める。高台の周りは建物を置かず、モデルの正面 (+Z) は
//! 低い建物だけにする (`Clearing`)。

use std::sync::Arc;

use camera_engine::{EvaluatedCamera, perspective_rh_zo};
use glam::{Mat4, Vec3};
use lucid_city::{
    CityAudioInput, CityGeometry, CityPlan, CityProfile, CityUniform, Clearing, FAR, SPEC_BANDS,
};
use lucid_core::VisualScore;
use lucid_core::score::{CueKind, OnsetKind, SectionKind};
use lucid_core::semantics::SceneId;
use lucid_core::spectrum::RealtimeSpectrum;

use crate::city_renderer::StageFrame;
use crate::lyric_wall::ActiveLyric;
use crate::silhouette::{PLATEAU_DEPTH, PLATEAU_RADIUS};

/// MMD 単位 → Lucid の街の単位 (≒ 10 m)。ミク (≒ 20) が街の 20 m ほどになる大きさで、
/// Lucid の空撮に近い高さから街を見渡せるようにしている。
pub const MMD_TO_CITY: f32 = 0.1;
/// 街の地面から高台の上面までの高さ (街の単位)。
pub const PLATEAU_HEIGHT: f32 = PLATEAU_DEPTH * MMD_TO_CITY;

/// 1 フレーム分の街の状態と、ステージ側の演出値。
pub struct ShowFrame {
    pub uniform: CityUniform,
    pub intensity: f32,
    pub beat: f32,
    pub is_final: bool,
    pub accent: [f32; 3],
    pub lyric: Option<ActiveLyric>,
    /// モデルが光になって消え始めてからの秒数（0 以下なら消えない）
    pub vanish: f32,
}

/// 曲の終わりに街の明かりが落ちていく秒数（Lucid の飛行ルートの終わりと同じ）。
const FINALE_SECS: f64 = 6.0;
/// モデルが消え始めるのは、街の明かりが落ち始める何秒前か。
const VANISH_LEAD_SECS: f64 = 1.5;

/// 曲 1 本ぶんの街 (ジオメトリと演出計画)。
pub struct CityShow {
    pub score: VisualScore,
    pub geo: Arc<CityGeometry>,
    plan: CityPlan,
    /// 高台の上面の中心 (街の座標)
    site: Vec3,
    final_chorus: Option<(f64, f64)>,
    /// 街の明かりが落ち始める時刻（短い曲では無し）
    finale: f64,
    /// 再生位置の PCM をその場で FFT し、Lucid と同じスペアナ (走査光の揺らぎ) を出す
    pcm: Option<Pcm>,
}

struct Pcm {
    samples: Vec<f32>,
    channels: usize,
    rate: f32,
    spectrum: RealtimeSpectrum,
}

impl CityShow {
    pub fn new(score: VisualScore) -> Self {
        let seed = score
            .direction
            .scenes
            .iter()
            .find(|e| e.scene == SceneId::ScanCity)
            .or(score.direction.scenes.first())
            .map_or(0x5EED, |e| e.seed);
        let mut prof = CityProfile::from_score(&score);
        let c = pick_site(&CityGeometry::generate(seed, &prof));
        prof.clearing = Some(Clearing {
            center: c,
            radius: PLATEAU_RADIUS * MMD_TO_CITY + 2.0,
            front: [0.0, 1.0],
            // 周囲は高台より低い街並みにして、その先の高層群・遠景まで見通せるようにする
            front_half_angle: std::f32::consts::PI,
            front_radius: 18.0,
            front_max_height: PLATEAU_HEIGHT * 0.6,
        });
        let geo = Arc::new(CityGeometry::generate(seed, &prof));
        let plan = CityPlan::new(&score, &geo, false);
        let final_chorus = score
            .music
            .sections
            .iter()
            .rev()
            .find(|s| matches!(s.kind, SectionKind::Chorus | SectionKind::Climax))
            .map(|s| (s.start, s.end));
        let site = Vec3::new(c[0], PLATEAU_HEIGHT, c[1]);
        // 曲の終わり = 最後の拍の少しあと（末尾の無音は含めない）
        let m = &score.music;
        let end = m
            .beats
            .last()
            .map_or(m.duration, |b| (b.t + 1.0).min(m.duration));
        let finale = if m.duration > 20.0 {
            end - FINALE_SECS
        } else {
            f64::INFINITY
        };
        Self {
            score,
            geo,
            plan,
            site,
            final_chorus,
            finale,
            pcm: None,
        }
    }

    /// 譜面だけ差し替える (歌詞を読み直したときなど)。PCM はそのまま使う。
    pub fn rescore(self, score: VisualScore) -> Self {
        let mut next = Self::new(score);
        next.pcm = self.pcm;
        next
    }

    /// 曲の PCM (インターリーブ) を渡すと、スペアナ連動の演出が有効になる。
    pub fn with_audio(mut self, samples: Vec<f32>, channels: usize, sample_rate: u32) -> Self {
        self.pcm = Some(Pcm {
            samples,
            channels: channels.max(1),
            rate: sample_rate as f32,
            spectrum: RealtimeSpectrum::new(sample_rate as f32),
        });
        self
    }

    pub fn duration(&self) -> f64 {
        self.score.music.duration
    }

    /// 時刻 `t` (秒) の街を `camera` (MMD カメラ) の視点で組み立てる。シークしても同じ結果になる。
    pub fn frame(
        &mut self,
        t: f64,
        camera: &EvaluatedCamera,
        width: u32,
        height: u32,
    ) -> ShowFrame {
        let m = &self.score.music;
        let env = &m.envelope;
        let level = env.sample(&env.energy, t);

        // 拍・オンセットの減衰パルス (直近のイベントからの経過で求める)
        let pulse = |t0: f64, peak: f32, tau: f32| -> f32 {
            let dt = (t - t0) as f32;
            if dt < 0.0 {
                0.0
            } else {
                peak.min(1.0) * (-dt / tau).exp()
            }
        };
        let bi = m.beats.partition_point(|b| b.t <= t);
        let beat = bi.checked_sub(1).map_or(0.0, |i| {
            pulse(m.beats[i].t, 0.42 + m.beats[i].strength, 0.18)
        });
        let (mut kick, mut snare) = (0.0f32, 0.0f32);
        let oi = m.onsets.partition_point(|o| o.t <= t);
        for o in m.onsets[..oi].iter().rev().take_while(|o| t - o.t < 0.8) {
            match o.kind {
                OnsetKind::Kick => kick = kick.max(pulse(o.t, 0.45 + o.strength, 0.14)),
                OnsetKind::Snare => snare = snare.max(pulse(o.t, 0.4 + o.strength, 0.14)),
                _ => {}
            }
        }
        snare = snare.max(env.sample(&env.snare, t) * 0.7);

        // 演出キュー (Lucid 本体と同じ式)
        let (mut build, mut drop, mut mod_pulse) = (0.0f32, 0.0f32, 0.0f32);
        for c in &self.score.direction.cues {
            if t < c.start || t > c.end + 1.5 {
                continue;
            }
            let p = ((t - c.start) / (c.end - c.start).max(1e-3)) as f32;
            match c.kind {
                CueKind::BuildUp if t <= c.end => {
                    build = build.max(p.clamp(0.0, 1.0).powi(2) * c.strength)
                }
                CueKind::Drop => drop = drop.max((-(t - c.start) as f32 * 1.8).exp() * c.strength),
                CueKind::Modulation => {
                    mod_pulse = mod_pulse.max((-(t - c.start) as f32 * 1.4).exp() * c.strength)
                }
                _ => {}
            }
        }
        let audio = CityAudioInput {
            kick,
            snare,
            level,
            build,
            drop,
            mod_pulse,
            vocal: env.sample(&env.vocal, t),
            tension: env.sample(&env.tension, t),
        };
        let light = 0.45 + 0.4 * level;
        let size = (width.max(1) as f32, height.max(1) as f32);
        let f = self
            .plan
            .frame(&self.geo, t, size, 0.5, light, &audio, false);
        let mut u = f.uniform;
        let (line, scan) = self
            .plan
            .palette_colors_at(f.scan_index, t, drop, mod_pulse, 0.0);
        u.col_line = [line[0], line[1], line[2], 0.55 + 0.45 * light];
        u.col_scan = [scan[0], scan[1], scan[2], 1.0 + 0.6 * level];
        u.look[0] = 1.0;
        u.lyric = [0.0; 4];
        if let Some(p) = &mut self.pcm {
            let bands = p.spectrum.update(
                &p.samples,
                p.channels,
                (t.max(0.0) * p.rate as f64) as usize,
                1.0 / 30.0,
            );
            for (b, c) in bands.chunks(4).enumerate().take(SPEC_BANDS) {
                u.spec[b / 4][b % 4] = c[0].max(c[1]).max(c[2]).max(c[3]);
            }
        }

        // カメラを MMD カメラに差し替える
        let s = MMD_TO_CITY;
        let lift = self.site;
        let view = Mat4::from_scale(Vec3::splat(s))
            * camera.view
            * Mat4::from_scale(Vec3::splat(1.0 / s))
            * Mat4::from_translation(-lift);
        let fov = camera.state.fov_deg.clamp(1.0, 179.0).to_radians();
        let proj = perspective_rh_zo(fov, size.0 / size.1, 0.02, FAR);
        let vp = proj * view;
        let eye = camera.state.camera_position * s + lift;
        u.view_proj = vp.to_cols_array_2d();
        u.inv_view_proj = vp.inverse().to_cols_array_2d();
        u.cam[0] = eye.x;
        u.cam[1] = eye.y;
        u.cam[2] = eye.z;
        u.focus[0] = eye.x;
        u.focus[1] = eye.z;
        // 曲の終わり: Lucid と同じく、カメラの真下から外へ街の明かりが落ちていく (境目は白く光る)
        if t >= self.finale {
            let a = ((t - self.finale) / FINALE_SECS) as f32;
            u.power = if a >= 1.0 {
                [1.0, 1e4, 0.0, 0.0]
            } else {
                let s = (a / 0.1).clamp(0.0, 1.0);
                [s * s * (3.0 - 2.0 * s), 6.0 + 240.0 * a.powf(1.4), 0.0, 0.0]
            };
        }
        // 走査光・小節頭のピンは高台 (モデル) から広がる
        for v in [&mut u.scan, &mut u.scan2, &mut u.ping] {
            v[0] = lift.x;
            v[1] = lift.z;
        }

        let sec_energy = m
            .sections
            .iter()
            .find(|sec| sec.start <= t && t < sec.end)
            .map_or(level, |sec| sec.energy);
        ShowFrame {
            uniform: u,
            intensity: (0.6 * level + 0.4 * sec_energy).clamp(0.0, 1.0),
            beat,
            is_final: self.final_chorus.is_some_and(|(a, b)| a <= t && t < b),
            accent: scan,
            lyric: self.lyric_at(t),
            vanish: (t - (self.finale - VANISH_LEAD_SECS)) as f32,
        }
    }

    /// 時刻 `t` に表示する歌詞行 (前後にフェード)。
    pub fn lyric_at(&self, t: f64) -> Option<ActiveLyric> {
        let lines = &self.score.lyrics.as_ref()?.lines;
        let i = lines.partition_point(|l| l.start <= t).checked_sub(1)?;
        let l = &lines[i];
        let end = lines.get(i + 1).map_or(l.end, |n| l.end.min(n.start));
        if t > end || l.text.trim().is_empty() {
            return None;
        }
        let fade_in = ((t - l.start) / 0.25).min(1.0);
        let fade_out = ((end - t) / 0.35).min(1.0);
        Some(ActiveLyric {
            line_index: i,
            text: l.text.clone(),
            alpha: fade_in.min(fade_out).clamp(0.0, 1.0) as f32,
            confidence: 1.0,
            progress: ((t - l.start) / (end - l.start).max(1e-3)).clamp(0.0, 1.0) as f32,
        })
    }

    /// カメラ自動生成用に曲構造を渡す。
    pub fn camera_score(&self) -> camera_engine::CameraScore {
        camera_score(&self.score)
    }
}

/// 高台を置く場所: 近くに建物が少なく、背後 (-Z) の 20〜60 先に高い建物が並ぶ所。
fn pick_site(geo: &CityGeometry) -> [f32; 2] {
    let mut best = ([0.0, 0.0], f32::MIN);
    for gx in -14..=14 {
        for gz in -14..=14 {
            let c = [gx as f32 * 4.0, gz as f32 * 4.0];
            let mut near = 0.0f32;
            for r in [2.0f32, 5.0, 8.0] {
                for k in 0..8 {
                    let a = k as f32 * std::f32::consts::FRAC_PI_4;
                    near = near.max(geo.height_at(c[0] + r * a.cos(), c[1] + r * a.sin()));
                }
            }
            let mut back = 0.0f32;
            for d in [20.0f32, 30.0, 40.0, 50.0, 60.0] {
                for k in -3..=3 {
                    let a = k as f32 * 0.2;
                    back += geo.height_at(c[0] + d * a.sin(), c[1] - d * a.cos());
                }
            }
            let score = back / 35.0 - 2.0 * near;
            if score > best.1 {
                best = (c, score);
            }
        }
    }
    best.0
}

/// lucid-core の Visual Score からカメラ自動生成用のスコアを作る。
pub fn camera_score(score: &VisualScore) -> camera_engine::CameraScore {
    use camera_engine::{CameraSection, CameraSectionKind as K};
    let m = &score.music;
    let last_chorus = m
        .sections
        .iter()
        .rposition(|s| matches!(s.kind, SectionKind::Chorus | SectionKind::Climax));
    camera_engine::CameraScore {
        duration: m.duration,
        beats: m.beats.iter().map(|b| b.t).collect(),
        sections: m
            .sections
            .iter()
            .enumerate()
            .map(|(i, s)| CameraSection {
                start: s.start,
                end: s.end,
                kind: match s.kind {
                    SectionKind::Intro => K::Intro,
                    SectionKind::Verse => K::Verse,
                    SectionKind::Build => K::Build,
                    SectionKind::Climax | SectionKind::Chorus => K::Chorus,
                    SectionKind::Bridge => K::Bridge,
                    SectionKind::Break => K::Break,
                    SectionKind::Outro => K::Outro,
                },
                energy: s.energy,
                is_final_chorus: Some(i) == last_chorus,
            })
            .collect(),
        lyric_spans: score
            .lyrics
            .as_ref()
            .map(|l| l.lines.iter().map(|l| (l.start, l.end)).collect())
            .unwrap_or_default(),
    }
}

impl ShowFrame {
    /// レンダラーに渡す 1 フレーム分の入力にする。
    pub fn stage<'a>(&'a self, show: &'a CityShow, t: f64) -> StageFrame<'a> {
        StageFrame {
            city: Some((&show.geo, &self.uniform)),
            time: t as f32,
            intensity: self.intensity,
            beat: self.beat,
            is_final: self.is_final,
            accent: self.accent,
            lyric: self.lyric.as_ref(),
            vanish: self.vanish,
        }
    }
}

impl StageFrame<'_> {
    /// 街も曲も無いフレーム (黒背景に高台とモデル)。
    pub fn empty(t: f64) -> Self {
        StageFrame {
            city: None,
            time: t as f32,
            intensity: 0.3,
            beat: 0.0,
            is_final: false,
            accent: [1.0, 0.55, 0.25],
            lyric: None,
            vanish: 0.0,
        }
    }
}

/// 街があればそのフレーム、無ければ空のフレーム。
pub fn stage_frame<'a>(
    show: Option<&'a CityShow>,
    f: Option<&'a ShowFrame>,
    t: f64,
) -> StageFrame<'a> {
    match (show, f) {
        (Some(s), Some(f)) => f.stage(s, t),
        _ => StageFrame::empty(t),
    }
}
