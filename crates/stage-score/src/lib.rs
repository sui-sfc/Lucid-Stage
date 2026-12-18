//! Stage Score: 音声デコード・曲構造/ビート解析・LRC 歌詞・クライマックス予算制・JSON キャッシュ。

pub mod analysis;
pub mod cache;
pub mod decode;
pub mod error;
pub mod lrc;
pub mod score;

pub use analysis::analyze_audio;
pub use cache::{compute_cache_key, load_or_analyze_score};
pub use decode::{DecodedAudio, decode_audio_file};
pub use error::ScoreError;
pub use lrc::{LyricLine, LyricWord, decode_text_bytes, load_lrc_file, parse_lrc};
pub use score::{
    ActiveLyric, AudioEnvelope, Beat, STAGE_SCORE_VERSION, Section, SectionKind, StageCue,
    StageScore,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_track(duration_sec: f64, bpm: f64) -> DecodedAudio {
        let sr = 22_050u32;
        let total = (duration_sec * f64::from(sr)) as usize;
        let beat_period = 60.0 / bpm;
        let mut samples = Vec::with_capacity(total);

        for i in 0..total {
            let t = (i as f64) / f64::from(sr);
            // 0..10s: Intro (静か), 10..22s: Verse (中), 22..34s: Chorus 1 (強),
            // 34..44s: Break (弱), 44..60s: Final Chorus (最強)
            let amp = if t < 10.0 {
                0.15
            } else if t < 22.0 {
                0.35
            } else if t < 34.0 {
                0.78
            } else if t < 44.0 {
                0.18
            } else {
                0.98
            };
            let beat_phase = t % beat_period;
            let kick = ((-beat_phase * 22.0).exp() * (std::f64::consts::TAU * 60.0 * beat_phase).sin()) as f32;
            let pad = (std::f64::consts::TAU * 220.0 * t).sin() as f32 * 0.35
                + (std::f64::consts::TAU * 440.0 * t).sin() as f32 * 0.25;
            samples.push(((kick * 0.65 + pad) * amp as f32).clamp(-1.0, 1.0));
        }

        DecodedAudio {
            sample_rate: sr,
            channels: 1,
            samples,
        }
    }

    #[test]
    fn analyzes_sections_and_enforces_single_final_chorus_climax_budget() {
        let audio = synthetic_track(60.0, 128.0);
        let score = analyze_audio("Synthetic Hand in Hand", &audio, None);

        assert!(!score.beats.is_empty());
        assert!(score.bpm >= 80.0 && score.bpm <= 180.0, "bpm={}", score.bpm);

        // ラスサビ (is_final_chorus == true) は曲全体で必ず 1 回だけ
        let final_choruses: Vec<&Section> = score
            .sections
            .iter()
            .filter(|s| s.is_final_chorus)
            .collect();
        assert_eq!(final_choruses.len(), 1);
        assert_eq!(final_choruses[0].budget_cap, 1.0);
        // ラスサビ以外のすべてのセクションは budget_cap < 1.0 に制限される
        for s in &score.sections {
            if !s.is_final_chorus {
                assert!(s.budget_cap < 0.9, "non-final section cap={}", s.budget_cap);
            }
        }

        // 歌詞なしでも StageCue が成立し、ラスサビの方が間奏より明るい
        let cue_break = score.evaluate_cue(39.0);
        let cue_final = score.evaluate_cue(52.0);
        assert!(cue_break.active_lyric.is_none());
        assert!(cue_final.intensity > cue_break.intensity);
        assert!(cue_final.window_density > cue_break.window_density);
    }

    #[test]
    fn parses_lrc_with_offset_word_tags_and_confidence() {
        let lrc = "\
[ti:Sample]
[offset:0]
[00:01.00]<00:01.00>Hand <00:01.40>in <00:01.80>Hand
[00:04.00]手を繋ごう
[00:04.40]短い行
[00:08.00](コーラス)
[00:12.00]
";
        let lines = parse_lrc(lrc, 30.0).unwrap();
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0].text, "Hand in Hand");
        assert_eq!(lines[0].words.len(), 3);
        assert_eq!(lines[0].confidence, 1.0);
        // 極端に短い行や括弧付きコーラスは確からしさが低くなる
        assert!(lines[1].confidence < 0.8);
        assert!(lines[3].confidence < 0.75);
    }

    #[test]
    fn wav_file_decode_and_json_cache_roundtrip() {
        let dir = std::env::temp_dir().join("lucid_stage_score_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let wav_path = dir.join("tone.wav");
        let lrc_path = dir.join("tone.lrc");
        let cache_dir = dir.join("cache");

        // 2 秒間の 16-bit PCM WAV を書き出す
        let sr = 16_000u32;
        let num_samples = sr * 2;
        let data_bytes = num_samples * 2;
        let mut wav = Vec::with_capacity(44 + data_bytes as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&1u16.to_le_bytes()); // mono
        wav.extend_from_slice(&sr.to_le_bytes());
        wav.extend_from_slice(&(sr * 2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_bytes.to_le_bytes());
        for i in 0..num_samples {
            let t = i as f32 / sr as f32;
            let s = ((std::f32::consts::TAU * 440.0 * t).sin() * 12000.0) as i16;
            wav.extend_from_slice(&s.to_le_bytes());
        }
        std::fs::write(&wav_path, wav).unwrap();
        std::fs::write(&lrc_path, "[00:00.20]テスト歌詞\n[00:01.80]\n").unwrap();

        let (score1, hit1) = load_or_analyze_score(&wav_path, Some(&lrc_path), &cache_dir).unwrap();
        assert!(!hit1);
        assert_eq!(score1.lyrics.len(), 1);

        let (score2, hit2) = load_or_analyze_score(&wav_path, Some(&lrc_path), &cache_dir).unwrap();
        assert!(hit2);
        assert_eq!(score1, score2);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scan_waves_propagate_past_screen_without_early_cutoff() {
        let score = StageScore {
            version: STAGE_SCORE_VERSION,
            title: "wave-test".to_string(),
            duration: 10.0,
            bpm: 120.0,
            beats: vec![
                Beat {
                    t: 0.0,
                    strength: 1.0,
                    downbeat: true,
                },
                Beat {
                    t: 2.0,
                    strength: 1.0,
                    downbeat: true,
                },
            ],
            sections: vec![Section {
                start: 0.0,
                end: 10.0,
                kind: SectionKind::Chorus,
                energy: 0.95,
                confidence: 1.0,
                is_final_chorus: true,
                budget_cap: 1.0,
            }],
            envelope: AudioEnvelope {
                fps: 10.0,
                energy: vec![240; 100],
                low: vec![240; 100],
                mid: vec![220; 100],
                high: vec![200; 100],
                onset: vec![180; 100],
            },
            lyrics: Vec::new(),
        };

        let cue_before_db = score.evaluate_cue(1.9);
        assert!(cue_before_db.scan_radii[0] > 350.0);
        assert_eq!(cue_before_db.scan_radius, cue_before_db.scan_radii[0]);

        // 新しいダウンビート (t=2.0) で slot 0 が発射されても、先行波は slot 1 で進み続ける
        let cue_after_db = score.evaluate_cue(2.2);
        assert!(cue_after_db.scan_radii[0] < 60.0);
        assert!(cue_after_db.scan_strengths[0] > 0.9);
        assert!(
            cue_after_db.scan_radii[1] > 400.0 && cue_after_db.scan_radii[1] <= 460.0,
            "expected slot 1 between 400 and 460, got {}",
            cue_after_db.scan_radii[1]
        );
        assert!(
            cue_after_db.scan_strengths[1] > 0.9,
            "expected full strength up to 460, got {}",
            cue_after_db.scan_strengths[1]
        );

        // フェード区間 (460..600) では滑らかに減衰し、600 以上で 0.0 になる
        let cue_fading = score.evaluate_cue(2.7);
        assert!(cue_fading.scan_radii[1] > 460.0 && cue_fading.scan_radii[1] < 600.0);
        assert!(cue_fading.scan_strengths[1] > 0.0 && cue_fading.scan_strengths[1] < 1.0);

        let cue_finished = score.evaluate_cue(3.15);
        assert!(cue_finished.scan_radii[1] >= 600.0);
        assert_eq!(cue_finished.scan_strengths[1], 0.0);
    }
}
