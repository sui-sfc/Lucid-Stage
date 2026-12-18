//! 演出台本: 曲の構造から「いつ、どれだけ光らせるか」と歌詞の出し方を決める。
//!
//! クライマックス予算制: 区間ごとに出力の上限を持ち、最大出力 (1.0) はラスサビ 1 回だけに使う。

use lucid_core::VisualScore;
use lucid_core::score::{SECTION_CONFIDENCE_MIN, SectionKind};

/// テーマ色（表示空間 RGB）。歌詞は白で固定なのでここには入れない。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    pub base: [f32; 3],
    pub accent: [f32; 3],
}

impl Theme {
    pub fn named(name: &str) -> Self {
        match name {
            "miku" => Self {
                base: [0.22, 0.85, 0.82],
                accent: [1.0, 0.36, 0.62],
            },
            "sunset" => Self {
                base: [1.0, 0.55, 0.25],
                accent: [0.62, 0.38, 1.0],
            },
            "mono" => Self {
                base: [0.75, 0.8, 0.9],
                accent: [0.95, 0.95, 1.0],
            },
            _ => Self {
                base: [0.25, 0.7, 1.0],
                accent: [1.0, 0.3, 0.75],
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SectionCue {
    pub start: f64,
    pub end: f64,
    pub kind: SectionKind,
    /// この区間の出力上限
    pub cap: f32,
    /// ラスサビ（最大出力を使う唯一の区間）
    pub finale: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LyricLineCue {
    pub start: f64,
    pub end: f64,
    pub text: String,
    /// 確からしさが低い行（小さく・弱く出す）
    pub weak: bool,
    pub key: u64,
}

#[derive(Debug, Clone)]
pub struct Script {
    pub duration: f64,
    pub bpm: f32,
    pub sections: Vec<SectionCue>,
    /// (時刻, 強さ, 小節頭か)
    pub beats: Vec<(f64, f32, bool)>,
    pub lyrics: Vec<LyricLineCue>,
    pub theme: Theme,
    energy: Vec<f32>,
    energy_fps: f32,
}

fn base_cap(kind: SectionKind) -> f32 {
    match kind {
        SectionKind::Intro => 0.3,
        SectionKind::Verse => 0.42,
        SectionKind::Build => 0.55,
        SectionKind::Chorus | SectionKind::Climax => 0.8,
        SectionKind::Bridge => 0.5,
        SectionKind::Break => 0.22,
        SectionKind::Outro => 0.3,
    }
}

fn smoothstep(e0: f64, e1: f64, x: f64) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    (t * t * (3.0 - 2.0 * t)) as f32
}

impl Script {
    /// 曲解析が無いとき（音声なし）の台本: 一定の出力。
    pub fn flat(duration: f64, theme: Theme) -> Self {
        Self {
            duration,
            bpm: 0.0,
            sections: vec![SectionCue {
                start: 0.0,
                end: duration,
                kind: SectionKind::Verse,
                cap: 0.5,
                finale: false,
            }],
            beats: Vec::new(),
            lyrics: Vec::new(),
            theme,
            energy: Vec::new(),
            energy_fps: 1.0,
        }
    }

    pub fn from_score(score: &VisualScore, theme: Theme) -> Self {
        let m = &score.music;
        let mut sections: Vec<SectionCue> = m
            .sections
            .iter()
            .map(|s| {
                let kind = s.staged_kind();
                SectionCue {
                    start: s.start,
                    end: s.end,
                    kind,
                    cap: base_cap(kind),
                    finale: false,
                }
            })
            .collect();
        if sections.is_empty() {
            sections.push(SectionCue {
                start: 0.0,
                end: m.duration,
                kind: SectionKind::Verse,
                cap: 0.5,
                finale: false,
            });
        }
        // ラスサビ = 最後の山場区間
        if let Some(last) = sections.iter_mut().rev().find(|s| s.kind.is_peak()) {
            last.cap = 1.0;
            last.finale = true;
        }

        let low_conf: Vec<(f64, f64)> = m
            .sections
            .iter()
            .filter(|s| s.confidence < SECTION_CONFIDENCE_MIN)
            .map(|s| (s.start, s.end))
            .collect();
        let lyrics = score
            .lyrics
            .as_ref()
            .map(|l| {
                l.lines
                    .iter()
                    .enumerate()
                    .filter(|(_, x)| !x.text.trim().is_empty())
                    .map(|(i, x)| {
                        let dur = x.end - x.start;
                        let mid = (x.start + x.end) * 0.5;
                        let weak = dur < 0.8
                            || x.text.chars().count() > 28
                            || low_conf.iter().any(|&(a, b)| (a..b).contains(&mid));
                        LyricLineCue {
                            start: x.start,
                            end: x.end.max(x.start + 0.5),
                            text: x.text.trim().to_string(),
                            weak,
                            key: i as u64 + 1,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();

        Self {
            duration: m.duration,
            bpm: m.bpm,
            sections,
            beats: m
                .beats
                .iter()
                .map(|b| (b.t, b.strength, b.downbeat))
                .collect(),
            lyrics,
            theme,
            energy: m
                .envelope
                .energy
                .iter()
                .map(|&v| v as f32 / 255.0)
                .collect(),
            energy_fps: m.envelope.fps.max(1.0),
        }
    }

    pub fn section_index(&self, t: f64) -> usize {
        self.sections
            .partition_point(|s| s.start <= t)
            .saturating_sub(1)
            .min(self.sections.len() - 1)
    }

    pub fn section_at(&self, t: f64) -> &SectionCue {
        &self.sections[self.section_index(t)]
    }

    fn energy_at(&self, t: f64) -> f32 {
        if self.energy.is_empty() {
            return 0.7;
        }
        let i = ((t * self.energy_fps as f64).max(0.0) as usize).min(self.energy.len() - 1);
        // 細かい揺れは光のちらつきになるので 1 秒ほどならす
        let span = self.energy_fps as usize;
        let lo = i.saturating_sub(span / 2);
        let hi = (i + span / 2).min(self.energy.len() - 1);
        self.energy[lo..=hi].iter().sum::<f32>() / (hi - lo + 1) as f32
    }

    /// 時刻 t の演出の出力 (0..1)。区間の境目は 1.5 秒かけてつなぐ。
    pub fn power(&self, t: f64) -> f32 {
        let i = self.section_index(t);
        let s = &self.sections[i];
        let mut cap = s.cap;
        if i > 0 {
            let prev = self.sections[i - 1].cap;
            cap = prev + (cap - prev) * smoothstep(s.start - 0.2, s.start + 1.3, t);
        }
        // 溜め: 山場の直前 2 秒で持ち上げる
        if let Some(next) = self.sections.get(i + 1)
            && next.kind.is_peak()
        {
            cap += (next.cap - cap).max(0.0) * 0.35 * smoothstep(next.start - 2.0, next.start, t);
        }
        (cap * (0.72 + 0.28 * self.energy_at(t))).clamp(0.0, 1.0)
    }

    /// 拍のパルス (0..1)。小節頭は強く、拍の直後に立ち上がってすぐ減衰する。
    pub fn beat_pulse(&self, t: f64) -> f32 {
        let i = self.beats.partition_point(|b| b.0 <= t);
        if i == 0 {
            return 0.0;
        }
        let (bt, strength, down) = self.beats[i - 1];
        let k = if down { 1.0 } else { 0.6 };
        (-(t - bt) as f32 * 7.0).exp() * k * strength.clamp(0.3, 1.0)
    }

    /// 表示中の歌詞と、その不透明度（出入りは 0.25 秒のフェード）。
    pub fn lyric_at(&self, t: f64) -> Option<(&LyricLineCue, f32)> {
        let i = self.lyrics.partition_point(|l| l.start - 0.15 <= t);
        let l = self.lyrics.get(i.checked_sub(1)?)?;
        let end = self
            .lyrics
            .get(i)
            .map_or(l.end, |n| l.end.min(n.start - 0.05))
            .max(l.start + 0.4);
        if t > end {
            return None;
        }
        let fade =
            smoothstep(l.start - 0.15, l.start + 0.1, t) * (1.0 - smoothstep(end - 0.25, end, t));
        Some((l, fade * if l.weak { 0.6 } else { 1.0 }))
    }

    /// 歌詞が表示される区間か（カメラの速度上限に使う）。
    pub fn lyric_visible(&self, t: f64) -> bool {
        self.lyric_at(t).is_some_and(|(_, a)| a > 0.05)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use lucid_core::score::*;

    pub(crate) fn synthetic_score() -> VisualScore {
        let kinds = [
            (0.0, 8.0, SectionKind::Intro),
            (8.0, 24.0, SectionKind::Verse),
            (24.0, 32.0, SectionKind::Build),
            (32.0, 48.0, SectionKind::Chorus),
            (48.0, 56.0, SectionKind::Break),
            (56.0, 72.0, SectionKind::Chorus),
            (72.0, 80.0, SectionKind::Outro),
        ];
        let json = serde_json::json!({
            "version": SCORE_VERSION,
            "meta": {"title": null, "artist": null, "album": null, "track": null, "disc": null},
            "music": {
                "duration": 80.0, "bpm": 120.0, "tempo_confidence": 1.0,
                "key": {"tonic": 0, "mode": "Major", "confidence": 1.0},
                "beats": (0..160).map(|i| serde_json::json!({"t": i as f64 * 0.5, "strength": 1.0, "downbeat": i % 4 == 0})).collect::<Vec<_>>(),
                "onsets": [], "chords": [],
                "sections": kinds.iter().enumerate().map(|(i, (s, e, k))| serde_json::json!({"start": s, "end": e, "label": format!("{i}"), "kind": k, "energy": 0.5, "confidence": 1.0})).collect::<Vec<_>>(),
                "envelope": {"fps": 10.0, "energy": vec![200u8; 800], "low": [], "mid": [], "high": [], "brightness": [], "onset": []}
            },
            "lyrics": null,
            "direction": {"mood": {"valence": 0.0, "arousal": 0.5}, "palettes": [], "cues": [], "chord_hue": [], "wire": [], "lyric_cues": []}
        });
        serde_json::from_value(json).expect("synthetic score")
    }

    #[test]
    fn climax_budget_peaks_only_in_last_chorus() {
        let s = Script::from_score(&synthetic_score(), Theme::named("miku"));
        let peak = |a: f64, b: f64| {
            (0..100)
                .map(|i| s.power(a + (b - a) * i as f64 / 100.0))
                .fold(0.0f32, f32::max)
        };
        let first_chorus = peak(34.0, 46.0);
        let last_chorus = peak(58.0, 70.0);
        let brk = peak(50.0, 55.0);
        assert!(
            last_chorus > first_chorus + 0.1,
            "{last_chorus} vs {first_chorus}"
        );
        assert!(first_chorus > brk + 0.2);
        assert_eq!(s.sections.iter().filter(|x| x.finale).count(), 1);
        assert!(s.beat_pulse(0.01) > 0.8);
        assert!(s.beat_pulse(0.4) < 0.1);
    }
}
