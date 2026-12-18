//! StageScore: 曲解析結果・クライマックス予算制・歌詞タイミングをまとめた演出台本。

use serde::{Deserialize, Serialize};

use crate::lrc::LyricLine;

/// キャッシュ互換バージョン。スキーマ変更時に上げる。
pub const STAGE_SCORE_VERSION: u32 = 1;

/// セクション種別（Lucid の Visual Score 準拠）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SectionKind {
    Intro,
    Verse,
    Build,
    Chorus,
    Bridge,
    Break,
    Outro,
}

impl SectionKind {
    pub fn is_chorus(self) -> bool {
        matches!(self, Self::Chorus)
    }

    pub fn label_str(self) -> &'static str {
        match self {
            Self::Intro => "Intro",
            Self::Verse => "Verse",
            Self::Build => "Build",
            Self::Chorus => "Chorus",
            Self::Bridge => "Bridge",
            Self::Break => "Break",
            Self::Outro => "Outro",
        }
    }
}

/// 楽曲の 1 セクション（クライマックス予算制の出力上限を保持）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Section {
    pub start: f64,
    pub end: f64,
    pub kind: SectionKind,
    /// 相対エネルギー (`0.0..=1.0`)。
    pub energy: f32,
    /// 推定の確からしさ (`0.0..=1.0`)。
    pub confidence: f32,
    /// 曲全体で 1 回だけの最大出力（ラスサビ）か。
    pub is_final_chorus: bool,
    /// このセクションに許される最大光量予算 (`0.0..=1.0`)。
    /// ラスサビのみ `1.0`、通常サビは `<= 0.78`、Aメロ/間奏はさらに低く制限される。
    pub budget_cap: f32,
}

/// ビートイベント。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Beat {
    pub t: f64,
    pub strength: f32,
    pub downbeat: bool,
}

/// 低解像度エネルギー・帯域エンベロープ（`fps` Hz サンプリング、`0..=255` 量子化）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioEnvelope {
    pub fps: f32,
    pub energy: Vec<u8>,
    pub low: Vec<u8>,
    pub mid: Vec<u8>,
    pub high: Vec<u8>,
    pub onset: Vec<u8>,
}

impl AudioEnvelope {
    pub fn sample_at(&self, t: f64) -> (f32, f32, f32, f32, f32) {
        if self.energy.is_empty() || self.fps <= 0.0 {
            return (0.25, 0.25, 0.25, 0.20, 0.0);
        }
        let pos = (t.max(0.0) * f64::from(self.fps)) as f32;
        let max_idx = self.energy.len() - 1;
        let i0 = (pos.floor() as usize).min(max_idx);
        let i1 = (i0 + 1).min(max_idx);
        let frac = (pos - i0 as f32).clamp(0.0, 1.0);
        let lerp_u8 = |v: &[u8]| -> f32 {
            let a = f32::from(v.get(i0).copied().unwrap_or(0)) / 255.0;
            let b = f32::from(v.get(i1).copied().unwrap_or(0)) / 255.0;
            a + (b - a) * frac
        };
        (
            lerp_u8(&self.energy),
            lerp_u8(&self.low),
            lerp_u8(&self.mid),
            lerp_u8(&self.high),
            lerp_u8(&self.onset),
        )
    }
}

/// キャッシュ可能な演出台本（Visual Score 相当）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StageScore {
    pub version: u32,
    pub title: String,
    pub duration: f64,
    pub bpm: f32,
    pub beats: Vec<Beat>,
    pub sections: Vec<Section>,
    pub envelope: AudioEnvelope,
    /// LRC が無い場合は空（歌詞なしでも光と構造のみで成立する）。
    #[serde(default)]
    pub lyrics: Vec<LyricLine>,
}

/// 時刻 `t` における表示中の歌詞情報。
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveLyric {
    pub line_index: usize,
    pub text: String,
    /// 行のフェードイン/アウト込みの不透明度 (`0.0..=1.0`)。
    pub alpha: f32,
    /// 確からしさ (`0.0..=1.0`)。低い行は小さく・弱く表示する。
    pub confidence: f32,
    /// 行内の進行度 (`0.0..=1.0`)。
    pub progress: f32,
}

/// 時刻 `t` における都市演出・光量・歌詞・ビートの統合キュー。
#[derive(Debug, Clone, PartialEq)]
pub struct StageCue {
    pub time: f64,
    pub section_kind: SectionKind,
    pub is_final_chorus: bool,
    /// セクション上限（クライマックス予算制）を適用した光量強度 (`0.0..=1.0`)。
    pub intensity: f32,
    /// ビート同期の減衰パルス (`0.0..=1.0`)。
    pub beat_pulse: f32,
    /// 小節頭（ダウンビート）パルス (`0.0..=1.0`)。
    pub downbeat_pulse: f32,
    /// 先頭スキャンライン波の距離（MMD ワールド単位）。後方互換のため保持。
    pub scan_radius: f32,
    /// 直近4つのダウンビートから発射された並走スキャン波の半径（MMD ワールド単位）。
    pub scan_radii: [f32; 4],
    /// 各並走スキャン波の現在強度（クライマックス予算・距離フェード適用後）。
    pub scan_strengths: [f32; 4],
    /// 窓の点灯率 (`0.0..=1.0`)。
    pub window_density: f32,
    /// 帯域エネルギー `[low, mid, high]`。
    pub bands: [f32; 3],
    /// 現在表示すべき歌詞（無ければ `None`）。
    pub active_lyric: Option<ActiveLyric>,
}

impl StageScore {
    /// 音声ファイル未指定時のデフォルト台本を生成する（120 BPM、歌詞なし）。
    pub fn default_ambient(duration: f64) -> Self {
        let dur = duration.max(10.0);
        let bpm = 120.0_f32;
        let beat_interval = 60.0 / f64::from(bpm);
        let mut beats = Vec::new();
        let mut idx = 0u32;
        let mut t = 0.0;
        while t < dur {
            beats.push(Beat {
                t,
                strength: if idx % 4 == 0 { 0.9 } else { 0.55 },
                downbeat: idx % 4 == 0,
            });
            idx += 1;
            t += beat_interval;
        }
        let sections = vec![Section {
            start: 0.0,
            end: dur,
            kind: SectionKind::Verse,
            energy: 0.45,
            confidence: 0.8,
            is_final_chorus: false,
            budget_cap: 0.52,
        }];
        Self {
            version: STAGE_SCORE_VERSION,
            title: "Ambient Stage".to_string(),
            duration: dur,
            bpm,
            beats,
            sections,
            envelope: AudioEnvelope {
                fps: 10.0,
                energy: vec![120; (dur * 10.0) as usize + 1],
                low: vec![110; (dur * 10.0) as usize + 1],
                mid: vec![120; (dur * 10.0) as usize + 1],
                high: vec![95; (dur * 10.0) as usize + 1],
                onset: vec![40; (dur * 10.0) as usize + 1],
            },
            lyrics: Vec::new(),
        }
    }

    /// 指定時刻 `t` が属するセクションを返す。
    pub fn section_at(&self, t: f64) -> Option<&Section> {
        if self.sections.is_empty() {
            return None;
        }
        let idx = self
            .sections
            .partition_point(|s| s.start <= t)
            .saturating_sub(1);
        self.sections.get(idx)
    }

    /// 指定時刻 `t` における歌詞表示状態を取得する。
    pub fn lyric_at(&self, t: f64) -> Option<ActiveLyric> {
        if self.lyrics.is_empty() {
            return None;
        }
        let idx = self.lyrics.partition_point(|l| l.start <= t);
        if idx == 0 {
            return None;
        }
        let line_index = idx - 1;
        let line = &self.lyrics[line_index];
        if t < line.start || t > line.end {
            return None;
        }
        let dur = (line.end - line.start).max(0.1);
        let age = (t - line.start) as f32;
        let remain = (line.end - t) as f32;
        let fade_in = (age / 0.18).clamp(0.0, 1.0);
        let fade_out = (remain / 0.22).clamp(0.0, 1.0);
        // 確からしさが低い行は不透明度も抑える
        let conf_alpha = 0.45 + 0.55 * line.confidence;
        let alpha = (fade_in * fade_out * conf_alpha).clamp(0.0, 1.0);

        Some(ActiveLyric {
            line_index,
            text: line.text.clone(),
            alpha,
            confidence: line.confidence,
            progress: ((t - line.start) / dur).clamp(0.0, 1.0) as f32,
        })
    }

    /// 時刻 `t` における `StageCue` を決定的に評価する。
    pub fn evaluate_cue(&self, t: f64) -> StageCue {
        let t = t.max(0.0);
        let (env_energy, low, mid, high, onset) = self.envelope.sample_at(t);

        let (section_kind, is_final_chorus, budget_cap, sec_energy) = match self.section_at(t) {
            Some(s) => (s.kind, s.is_final_chorus, s.budget_cap, s.energy),
            None => (SectionKind::Verse, false, 0.5, 0.4),
        };

        // 直近のビート・ダウンビートからの経過時間から減衰パルスを計算
        let (beat_pulse, downbeat_pulse, _scan_age) = self.beat_pulses_at(t);

        // クライマックス予算制: セクション上限 budget_cap を決して超えない強度に抑える
        let raw_drive = (0.50 * sec_energy + 0.35 * env_energy + 0.15 * onset).clamp(0.0, 1.0);
        let intensity = (raw_drive * budget_cap + 0.18 * beat_pulse * budget_cap).min(budget_cap);

        // 並走スキャン波: ダウンビート発射後もリセットせず画面外まで走り抜ける
        let (scan_radii, scan_strengths) = self.scan_waves_at(t);
        let scan_radius = scan_radii[0];

        // 窓の点灯率もセクション構造と予算に連動（サビで増光、間奏で減光）
        let window_density = match section_kind {
            SectionKind::Chorus if is_final_chorus => 0.85,
            SectionKind::Chorus => 0.65,
            SectionKind::Build => 0.50,
            SectionKind::Verse | SectionKind::Bridge => 0.38,
            SectionKind::Break | SectionKind::Intro | SectionKind::Outro => 0.22,
        } * (0.75 + 0.25 * env_energy);

        StageCue {
            time: t,
            section_kind,
            is_final_chorus,
            intensity: intensity.clamp(0.0, 1.0),
            beat_pulse: (beat_pulse * budget_cap).clamp(0.0, 1.0),
            downbeat_pulse: (downbeat_pulse * budget_cap).clamp(0.0, 1.0),
            scan_radius,
            scan_radii,
            scan_strengths,
            window_density: window_density.clamp(0.05, 0.95),
            bands: [low, mid, high],
            active_lyric: self.lyric_at(t),
        }
    }

    fn scan_speed_for(kind: SectionKind, is_final_chorus: bool) -> f32 {
        match kind {
            SectionKind::Chorus if is_final_chorus => 195.0,
            SectionKind::Chorus => 175.0,
            SectionKind::Build => 155.0,
            SectionKind::Break | SectionKind::Intro | SectionKind::Outro => 120.0,
            _ => 140.0,
        }
    }

    /// 直近4つのダウンビートから発射された並走スキャン波の半径・強度を計算する。
    /// 新しい小節が来ても先行波はリセットせず、画面外 (`SCAN_FADE_START..SCAN_FADE_END`) まで駆け抜けさせる。
    fn scan_waves_at(&self, t: f64) -> ([f32; 4], [f32; 4]) {
        const SCAN_FADE_START: f32 = 460.0;
        const SCAN_FADE_END: f32 = 600.0;

        let mut radii = [0.0_f32; 4];
        let mut strengths = [0.0_f32; 4];
        let mut launches: [(f64, f32); 4] = [(0.0, 0.0); 4];
        let mut count = 0usize;

        let has_downbeats = self.beats.iter().any(|b| b.downbeat);
        if has_downbeats {
            let idx = self.beats.partition_point(|b| b.t <= t);
            for b in self.beats[..idx].iter().rev() {
                if b.downbeat {
                    launches[count] = (b.t, b.strength);
                    count += 1;
                    if count == 4 {
                        break;
                    }
                }
            }
        } else {
            let k_max = (t / 2.0).floor() as i64;
            for slot in 0..4 {
                let k = k_max - (slot as i64);
                if k < 0 {
                    break;
                }
                launches[count] = ((k as f64) * 2.0, 1.0);
                count += 1;
            }
        }

        for slot in 0..count {
            let (t_launch, beat_strength) = launches[slot];
            let age = (t - t_launch).max(0.0) as f32;
            let (sec_kind, is_final, budget_cap) = match self.section_at(t_launch) {
                Some(s) => (s.kind, s.is_final_chorus, s.budget_cap),
                None => (SectionKind::Verse, false, 0.5),
            };
            let speed = Self::scan_speed_for(sec_kind, is_final);
            let r = age * speed;
            radii[slot] = r;

            let fade = if r <= SCAN_FADE_START {
                1.0
            } else if r >= SCAN_FADE_END {
                0.0
            } else {
                let u = (r - SCAN_FADE_START) / (SCAN_FADE_END - SCAN_FADE_START);
                1.0 - u * u * (3.0 - 2.0 * u)
            };
            let beat_strength_factor = beat_strength.clamp(0.45, 1.0);
            strengths[slot] = (budget_cap * beat_strength_factor * fade).clamp(0.0, 1.0);
        }

        (radii, strengths)
    }

    fn beat_pulses_at(&self, t: f64) -> (f32, f32, f64) {
        if self.beats.is_empty() {
            let phase = t % 0.5;
            let db_phase = t % 2.0;
            return (
                (-phase as f32 * 7.0).exp(),
                (-db_phase as f32 * 4.0).exp(),
                db_phase,
            );
        }
        let idx = self.beats.partition_point(|b| b.t <= t);
        let beat_pulse = if idx > 0 {
            let b = &self.beats[idx - 1];
            let dt = (t - b.t).max(0.0) as f32;
            b.strength * (-dt * 7.5).exp()
        } else {
            0.0
        };

        let mut last_downbeat_t = 0.0;
        let mut downbeat_strength = 0.0_f32;
        for b in self.beats[..idx].iter().rev() {
            if b.downbeat {
                last_downbeat_t = b.t;
                downbeat_strength = b.strength;
                break;
            }
        }
        let scan_age = (t - last_downbeat_t).max(0.0);
        let downbeat_pulse = downbeat_strength * (-(scan_age as f32) * 3.8).exp();
        (beat_pulse, downbeat_pulse, scan_age)
    }
}
