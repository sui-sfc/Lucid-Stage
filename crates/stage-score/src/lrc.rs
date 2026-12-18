//! LRC 歌詞パーサー（UTF-8 / Shift_JIS 自動判定、拡張 LRC 単語タイミング、確からしさ推定対応）。

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::ScoreError;

/// 拡張 LRC の単語タイムスタンプ。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LyricWord {
    pub t: f64,
    pub text: String,
}

/// 1 行分のタイムスタンプ付き歌詞。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LyricLine {
    /// 表示開始時刻（秒）。
    pub start: f64,
    /// 表示終了時刻（秒）。
    pub end: f64,
    /// 表示テキスト。
    pub text: String,
    /// 単語単位タイミング（拡張 LRC の場合）。
    #[serde(default)]
    pub words: Vec<LyricWord>,
    /// タイミングおよび可読性の確からしさ (`0.0..=1.0`)。
    /// 低い行はレンダラー側で小さく・弱く表示して違和感を逃がす（仕様書 4 節）。
    pub confidence: f32,
}

/// バイト列を UTF-8 または Shift_JIS としてデコードする。
pub fn decode_text_bytes(bytes: &[u8]) -> String {
    let trimmed = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if let Ok(s) = std::str::from_utf8(trimmed) {
        return s.to_string();
    }
    let (decoded, _, _) = encoding_rs::SHIFT_JIS.decode(trimmed);
    decoded.into_owned()
}

/// ファイルから LRC 歌詞を読み込む。
pub fn load_lrc_file(path: impl AsRef<Path>, track_duration: f64) -> Result<Vec<LyricLine>, ScoreError> {
    let path_ref = path.as_ref();
    let bytes = fs::read(path_ref).map_err(|source| ScoreError::Io {
        path: path_ref.to_path_buf(),
        source,
    })?;
    let text = decode_text_bytes(&bytes);
    parse_lrc(&text, track_duration).ok_or_else(|| ScoreError::InvalidLrc {
        path: path_ref.to_path_buf(),
    })
}

/// LRC 文字列を解析して開始・終了時刻と確からしさ付きの `LyricLine` 列を返す。
pub fn parse_lrc(text: &str, track_duration: f64) -> Option<Vec<LyricLine>> {
    let mut offset_sec = 0.0_f64;
    let mut raw_entries: Vec<(f64, String, Vec<LyricWord>)> = Vec::new();

    for raw in text.lines() {
        let mut rest = raw.trim();
        let mut times = Vec::new();
        while let Some(stripped) = rest.strip_prefix('[') {
            let Some(end) = stripped.find(']') else {
                break;
            };
            let tag = &stripped[..end];
            if let Some(t) = parse_time_tag(tag) {
                times.push(t);
            } else if let Some(val) = tag.strip_prefix("offset:") {
                offset_sec = val.trim().parse::<f64>().unwrap_or(0.0) / 1000.0;
            }
            rest = stripped[end + 1..].trim_start();
        }
        if times.is_empty() {
            continue;
        }
        let (plain, words) = parse_inline_words(rest);
        for t in times {
            raw_entries.push((t, plain.clone(), words.clone()));
        }
    }

    if raw_entries.is_empty() {
        return None;
    }

    for (t, _, words) in &mut raw_entries {
        *t = (*t - offset_sec).max(0.0);
        for w in words.iter_mut() {
            w.t = (w.t - offset_sec).max(0.0);
        }
    }
    raw_entries.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut lines = Vec::new();
    for i in 0..raw_entries.len() {
        let (start, ref plain, ref words) = raw_entries[i];
        if plain.is_empty() {
            // 空行は前の行の終了マーカーとして使う
            continue;
        }
        let next_start = raw_entries.get(i + 1).map(|e| e.0);
        let default_end = (start + 4.8).min(track_duration.max(start + 1.0));
        let end = match next_start {
            Some(ns) if ns > start + 0.15 => ns.min(start + 7.0),
            Some(_) => (start + 1.8).min(default_end),
            None => default_end,
        };

        let dur = (end - start).max(0.0);
        let char_count = plain.chars().count();
        let mut confidence = 0.92_f32;
        // 拡張 LRC の単語タイミングがある行は確からしさが高い
        if !words.is_empty() {
            confidence = 1.0;
        }
        // 極端に短い行や文字密度が高すぎる行、開始時刻が曲長を超える行は確からしさを下げる
        if dur < 0.7 {
            confidence *= 0.55;
        }
        if char_count > 36 {
            confidence *= 0.72;
        }
        if plain.starts_with('(') || plain.starts_with('（') {
            // コーラス・掛け合い補足などは控えめに
            confidence *= 0.65;
        }
        if track_duration > 0.0 && start >= track_duration {
            confidence *= 0.4;
        }

        lines.push(LyricLine {
            start,
            end,
            text: plain.clone(),
            words: words.clone(),
            confidence: confidence.clamp(0.25, 1.0),
        });
    }

    if lines.is_empty() {
        None
    } else {
        Some(lines)
    }
}

fn parse_time_tag(s: &str) -> Option<f64> {
    let (m, rest) = s.split_once(':')?;
    let m: f64 = m.trim().parse().ok()?;
    let rest = rest.replacen(':', ".", 1);
    let sec: f64 = rest.trim().parse().ok()?;
    if m.is_finite() && sec.is_finite() && m >= 0.0 && sec >= 0.0 {
        Some(m * 60.0 + sec)
    } else {
        None
    }
}

fn parse_inline_words(s: &str) -> (String, Vec<LyricWord>) {
    if !s.contains('<') {
        return (s.trim().to_string(), Vec::new());
    }
    let mut words = Vec::new();
    let mut plain = String::new();
    let mut rest = s;
    let mut current: Option<f64> = None;

    loop {
        let (before, after) = match rest.find('<') {
            Some(idx) => (&rest[..idx], Some(&rest[idx + 1..])),
            None => (rest, None),
        };
        if !before.is_empty() {
            plain.push_str(before);
            if let Some(t) = current {
                words.push(LyricWord {
                    t,
                    text: before.to_string(),
                });
            }
        }
        let Some(after) = after else { break };
        let Some(end) = after.find('>') else {
            plain.push_str(after);
            break;
        };
        current = parse_time_tag(&after[..end]);
        rest = &after[end + 1..];
    }

    (plain.trim().to_string(), words)
}
