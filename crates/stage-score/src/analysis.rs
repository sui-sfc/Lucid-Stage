//! 音楽特徴量抽出・BPM/ビート推定・セクション分割・クライマックス予算割り当て。

use realfft::RealFftPlanner;

use crate::decode::DecodedAudio;
use crate::lrc::LyricLine;
use crate::score::{AudioEnvelope, Beat, STAGE_SCORE_VERSION, Section, SectionKind, StageScore};

const FFT_SIZE: usize = 2048;
const ENVELOPE_FPS: f32 = 30.0;

/// デコード済み音声と任意の LRC 歌詞から `StageScore` を構築する。
pub fn analyze_audio(
    title: impl Into<String>,
    audio: &DecodedAudio,
    lyrics: Option<Vec<LyricLine>>,
) -> StageScore {
    let mono = audio.to_mono();
    let sr = audio.sample_rate.max(1) as f64;
    let duration = audio.duration_secs();

    let (envelope, onset_curve, rms_curve) = extract_envelope_and_bands(&mono, sr);
    let (bpm, beats) = estimate_bpm_and_beats(&onset_curve, f64::from(envelope.fps), duration);
    let sections = segment_sections(&rms_curve, f64::from(envelope.fps), duration);

    StageScore {
        version: STAGE_SCORE_VERSION,
        title: title.into(),
        duration,
        bpm,
        beats,
        sections,
        envelope,
        lyrics: lyrics.unwrap_or_default(),
    }
}

fn extract_envelope_and_bands(mono: &[f32], sample_rate: f64) -> (AudioEnvelope, Vec<f32>, Vec<f32>) {
    let hop = ((sample_rate / f64::from(ENVELOPE_FPS)).round() as usize).max(1);
    let frame_count = if mono.is_empty() {
        1
    } else {
        (mono.len() / hop).max(1)
    };

    let mut planner = RealFftPlanner::<f32>::new();
    let r2c = planner.plan_fft_forward(FFT_SIZE);
    let mut input = r2c.make_input_vec();
    let mut spectrum = r2c.make_output_vec();
    let mut scratch = r2c.make_scratch_vec();

    // Hann 窓
    let window: Vec<f32> = (0..FFT_SIZE)
        .map(|i| {
            let phase = std::f32::consts::TAU * (i as f32) / (FFT_SIZE as f32);
            0.5 * (1.0 - phase.cos())
        })
        .collect();

    let bin_hz = (sample_rate as f32) / (FFT_SIZE as f32);
    let low_end = ((250.0 / bin_hz).round() as usize).clamp(1, spectrum.len() - 1);
    let mid_end = ((2400.0 / bin_hz).round() as usize).clamp(low_end + 1, spectrum.len() - 1);

    let mut raw_energy = Vec::with_capacity(frame_count);
    let mut raw_low = Vec::with_capacity(frame_count);
    let mut raw_mid = Vec::with_capacity(frame_count);
    let mut raw_high = Vec::with_capacity(frame_count);
    let mut raw_onset = Vec::with_capacity(frame_count);
    let mut prev_mag = vec![0.0_f32; spectrum.len()];

    for f in 0..frame_count {
        let start = f * hop;
        let mut sum_sq = 0.0_f32;
        for i in 0..FFT_SIZE {
            let s = mono.get(start + i).copied().unwrap_or(0.0);
            sum_sq += s * s;
            input[i] = s * window[i];
        }
        let rms = (sum_sq / (FFT_SIZE as f32)).sqrt();
        raw_energy.push(rms);

        let _ = r2c.process_with_scratch(&mut input, &mut spectrum, &mut scratch);

        let mut low = 0.0_f32;
        let mut mid = 0.0_f32;
        let mut high = 0.0_f32;
        let mut flux = 0.0_f32;

        for (bin, c) in spectrum.iter().enumerate() {
            let mag = (c.re * c.re + c.im * c.im).sqrt();
            let diff = (mag - prev_mag[bin]).max(0.0);
            prev_mag[bin] = mag;
            flux += diff;
            if bin > 0 && bin < low_end {
                low += mag;
            } else if bin < mid_end {
                mid += mag;
            } else if bin >= mid_end {
                high += mag;
            }
        }

        raw_low.push(low / (low_end.max(1) as f32));
        raw_mid.push(mid / ((mid_end - low_end).max(1) as f32));
        raw_high.push(high / ((spectrum.len() - mid_end).max(1) as f32));
        raw_onset.push(flux);
    }

    let norm_energy = normalize_percentile(&raw_energy, 0.96);
    let norm_low = normalize_percentile(&raw_low, 0.96);
    let norm_mid = normalize_percentile(&raw_mid, 0.96);
    let norm_high = normalize_percentile(&raw_high, 0.96);
    let norm_onset = normalize_percentile(&raw_onset, 0.98);

    let to_u8 = |v: &[f32]| -> Vec<u8> {
        v.iter()
            .map(|&x| (x.clamp(0.0, 1.0) * 255.0).round() as u8)
            .collect()
    };

    let envelope = AudioEnvelope {
        fps: ENVELOPE_FPS,
        energy: to_u8(&norm_energy),
        low: to_u8(&norm_low),
        mid: to_u8(&norm_mid),
        high: to_u8(&norm_high),
        onset: to_u8(&norm_onset),
    };
    (envelope, norm_onset, norm_energy)
}

fn normalize_percentile(values: &[f32], percentile: f32) -> Vec<f32> {
    if values.is_empty() {
        return Vec::new();
    }
    let mut sorted: Vec<f32> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if sorted.is_empty() {
        return vec![0.0; values.len()];
    }
    sorted.sort_by(|a, b| a.total_cmp(b));
    let idx = ((sorted.len() - 1) as f32 * percentile.clamp(0.5, 1.0)).round() as usize;
    let scale = sorted[idx].max(1e-6);
    values
        .iter()
        .map(|&v| (v / scale).clamp(0.0, 1.0))
        .collect()
}

fn estimate_bpm_and_beats(onset: &[f32], fps: f64, duration: f64) -> (f32, Vec<Beat>) {
    // 自己相関で 70..=180 BPM を探索する
    let min_bpm = 70.0_f64;
    let max_bpm = 180.0_f64;
    let min_lag = ((fps * 60.0 / max_bpm).floor() as usize).max(1);
    let max_lag = ((fps * 60.0 / min_bpm).ceil() as usize).min(onset.len().saturating_sub(1));

    let mut best_lag = ((fps * 60.0 / 128.0).round() as usize).max(1);
    let mut best_score = -1.0_f64;

    if max_lag > min_lag && onset.len() > max_lag * 2 {
        for lag in min_lag..=max_lag {
            let mut acc = 0.0_f64;
            let n = onset.len() - lag;
            for i in 0..n {
                acc += f64::from(onset[i]) * f64::from(onset[i + lag]);
            }
            let bpm_cand = 60.0 * fps / (lag as f64);
            // ポップス・ボカロ楽曲帯 (110..155 BPM) に緩やかな事前重み
            let prior = (-((bpm_cand - 128.0) / 45.0).powi(2)).exp() * 0.25 + 0.75;
            let score = (acc / (n as f64)) * prior;
            if score > best_score {
                best_score = score;
                best_lag = lag;
            }
        }
    }

    let bpm = ((60.0 * fps / (best_lag as f64)) as f32).clamp(60.0, 200.0);
    let period = 60.0 / f64::from(bpm);

    // 位相合わせ: 1 拍分を 16 分割してオンセット総和が最大の開始位相を採用
    let mut best_phase = 0.0_f64;
    let mut best_phase_score = -1.0_f64;
    for step in 0..16 {
        let phase = period * (step as f64) / 16.0;
        let mut score = 0.0_f64;
        let mut t = phase;
        while t < duration {
            let idx = (t * fps).round() as usize;
            if let Some(&v) = onset.get(idx) {
                score += f64::from(v);
            }
            t += period;
        }
        if score > best_phase_score {
            best_phase_score = score;
            best_phase = phase;
        }
    }

    let mut beats = Vec::new();
    let mut beat_idx = 0u32;
    let mut t = best_phase;
    while t <= duration {
        let idx = (t * fps).round() as usize;
        let local_onset = onset.get(idx).copied().unwrap_or(0.3);
        let downbeat = beat_idx % 4 == 0;
        let strength = if downbeat {
            (0.65 + 0.35 * local_onset).clamp(0.4, 1.0)
        } else {
            (0.40 + 0.45 * local_onset).clamp(0.25, 0.9)
        };
        beats.push(Beat {
            t,
            strength,
            downbeat,
        });
        beat_idx += 1;
        t += period;
    }

    (bpm, beats)
}

/// エネルギー曲線からセクションを分割し、クライマックス予算制を割り当てる。
///
/// 仕様書 2 節: 「強弱の設計図: セクションごとの出力上限を持ち、最大出力はラスサビ 1 回だけ」
fn segment_sections(rms: &[f32], fps: f64, duration: f64) -> Vec<Section> {
    if duration <= 0.1 || rms.is_empty() {
        return vec![Section {
            start: 0.0,
            end: duration.max(1.0),
            kind: SectionKind::Verse,
            energy: 0.45,
            confidence: 0.5,
            is_final_chorus: false,
            budget_cap: 0.50,
        }];
    }

    // 曲長に応じて 8〜16 秒程度のウィンドウで粗くブロック分けして統合する
    let block_sec = if duration < 45.0 {
        (duration / 4.0).max(4.0)
    } else if duration < 120.0 {
        10.0
    } else {
        14.0
    };
    let num_blocks = ((duration / block_sec).ceil() as usize).max(1);
    let mut block_energies = Vec::with_capacity(num_blocks);

    for b in 0..num_blocks {
        let s = (b as f64) * block_sec;
        let e = ((b + 1) as f64 * block_sec).min(duration);
        let i0 = ((s * fps).floor() as usize).min(rms.len() - 1);
        let i1 = ((e * fps).ceil() as usize).clamp(i0 + 1, rms.len());
        let mean = rms[i0..i1].iter().copied().sum::<f32>() / ((i1 - i0) as f32);
        block_energies.push((s, e, mean));
    }

    let mean_all =
        block_energies.iter().map(|b| b.2).sum::<f32>() / (block_energies.len() as f32);
    let max_all = block_energies
        .iter()
        .map(|b| b.2)
        .fold(0.001_f32, f32::max);

    let chorus_thresh = (mean_all + (max_all - mean_all) * 0.42).clamp(0.45, 0.85);
    let break_thresh = (mean_all * 0.72).clamp(0.15, 0.42);

    let mut raw_sections: Vec<Section> = Vec::with_capacity(num_blocks);
    for (idx, &(start, end, energy)) in block_energies.iter().enumerate() {
        let is_first = idx == 0;
        let is_last = idx + 1 == num_blocks;
        let next_is_high = block_energies
            .get(idx + 1)
            .map(|b| b.2 >= chorus_thresh)
            .unwrap_or(false);

        let kind = if is_first && num_blocks >= 3 && energy < chorus_thresh {
            SectionKind::Intro
        } else if is_last && num_blocks >= 3 && energy < chorus_thresh {
            SectionKind::Outro
        } else if energy >= chorus_thresh {
            SectionKind::Chorus
        } else if next_is_high && energy >= break_thresh {
            SectionKind::Build
        } else if energy <= break_thresh && idx > 0 && !is_last {
            SectionKind::Break
        } else {
            SectionKind::Verse
        };

        let rel_energy = (energy / max_all).clamp(0.0, 1.0);
        let confidence = (0.55 + 0.45 * (energy - mean_all).abs() / max_all).clamp(0.4, 0.98);

        // 隣接する同一種別のブロックを結合する
        if let Some(prev) = raw_sections.last_mut()
            && prev.kind == kind
        {
            let prev_len = (prev.end - prev.start) as f32;
            let cur_len = (end - start) as f32;
            prev.energy = (prev.energy * prev_len + rel_energy * cur_len) / (prev_len + cur_len);
            prev.confidence = prev.confidence.max(confidence);
            prev.end = end;
            continue;
        }

        raw_sections.push(Section {
            start,
            end,
            kind,
            energy: rel_energy,
            confidence,
            is_final_chorus: false,
            budget_cap: 0.5,
        });
    }

    // クライマックス予算制: 曲全体で最大出力 (budget_cap = 1.0) はラスサビ 1 回だけ
    let final_chorus_idx = raw_sections
        .iter()
        .enumerate()
        .rev()
        .find(|(_, s)| s.kind == SectionKind::Chorus)
        .map(|(i, _)| i)
        .or_else(|| {
            // サビ判定が無い短い曲でも最も高エネルギーな後半セクション 1 つを頂点にする
            raw_sections
                .iter()
                .enumerate()
                .max_by(|(_, a), (_, b)| a.energy.total_cmp(&b.energy))
                .map(|(i, _)| i)
        });

    for (idx, sec) in raw_sections.iter_mut().enumerate() {
        let is_peak = Some(idx) == final_chorus_idx;
        sec.is_final_chorus = is_peak;
        if is_peak {
            sec.kind = SectionKind::Chorus;
            sec.budget_cap = 1.0;
        } else {
            sec.budget_cap = match sec.kind {
                SectionKind::Chorus => 0.78,
                SectionKind::Build => 0.62,
                SectionKind::Bridge => 0.56,
                SectionKind::Verse => 0.48,
                SectionKind::Intro | SectionKind::Outro => 0.34,
                SectionKind::Break => 0.28,
            };
        }
    }

    raw_sections
}
