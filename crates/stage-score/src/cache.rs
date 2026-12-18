//! StageScore の JSON キャッシュ機構（再起動時の再解析を回避する）。

use std::fs;
use std::path::{Path, PathBuf};

use tracing::info;

use crate::analysis::analyze_audio;
use crate::decode::decode_audio_file;
use crate::error::ScoreError;
use crate::lrc::load_lrc_file;
use crate::score::{STAGE_SCORE_VERSION, StageScore};

/// 音声ファイル＋任意 LRC ファイルの内容から決定的なキャッシュキーを生成する。
pub fn compute_cache_key(audio_path: &Path, lrc_path: Option<&Path>) -> Result<String, ScoreError> {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let feed = |h: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *h ^= u64::from(b);
            *h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };

    feed(&mut hash, &STAGE_SCORE_VERSION.to_le_bytes());

    let audio_meta = fs::metadata(audio_path).map_err(|source| ScoreError::Io {
        path: audio_path.to_path_buf(),
        source,
    })?;
    feed(&mut hash, &audio_meta.len().to_le_bytes());
    if let Some(name) = audio_path.file_name() {
        feed(&mut hash, name.as_encoded_bytes());
    }
    // 先頭・末尾 64KB をサンプルハッシュして高速に同一性判定
    let audio_bytes = fs::read(audio_path).map_err(|source| ScoreError::Io {
        path: audio_path.to_path_buf(),
        source,
    })?;
    let head = &audio_bytes[..audio_bytes.len().min(65536)];
    feed(&mut hash, head);
    if audio_bytes.len() > 65536 {
        feed(&mut hash, &audio_bytes[audio_bytes.len() - 65536..]);
    }

    if let Some(lrc) = lrc_path {
        let lrc_bytes = fs::read(lrc).map_err(|source| ScoreError::Io {
            path: lrc.to_path_buf(),
            source,
        })?;
        feed(&mut hash, b"LRC:");
        feed(&mut hash, &lrc_bytes);
    } else {
        feed(&mut hash, b"NO_LRC");
    }

    Ok(format!("score_v{STAGE_SCORE_VERSION}_{hash:016x}.json"))
}

/// キャッシュがあれば読み込み、無ければ音声＋LRC を解析して JSON キャッシュを保存する。
pub fn load_or_analyze_score(
    audio_path: &Path,
    lrc_path: Option<&Path>,
    cache_dir: &Path,
) -> Result<(StageScore, bool), ScoreError> {
    let key = compute_cache_key(audio_path, lrc_path)?;
    let cache_path: PathBuf = cache_dir.join(key);

    if cache_path.exists()
        && let Ok(text) = fs::read_to_string(&cache_path)
        && let Ok(score) = serde_json::from_str::<StageScore>(&text)
        && score.version == STAGE_SCORE_VERSION
    {
        info!(
            cache = %cache_path.display(),
            bpm = score.bpm,
            sections = score.sections.len(),
            lyrics = score.lyrics.len(),
            "Loaded StageScore from cache"
        );
        return Ok((score, true));
    }

    let decoded = decode_audio_file(audio_path)?;
    let duration = decoded.duration_secs();
    let lyrics = match lrc_path {
        Some(p) => Some(load_lrc_file(p, duration)?),
        None => None,
    };
    let title = audio_path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Untitled".to_string());

    let score = analyze_audio(title, &decoded, lyrics);

    fs::create_dir_all(cache_dir).map_err(|source| ScoreError::Io {
        path: cache_dir.to_path_buf(),
        source,
    })?;
    let json = serde_json::to_string_pretty(&score)?;
    fs::write(&cache_path, json).map_err(|source| ScoreError::Io {
        path: cache_path.clone(),
        source,
    })?;

    info!(
        cache = %cache_path.display(),
        duration = score.duration,
        bpm = score.bpm,
        sections = score.sections.len(),
        lyrics = score.lyrics.len(),
        "Analyzed audio and saved StageScore cache"
    );
    Ok((score, false))
}
