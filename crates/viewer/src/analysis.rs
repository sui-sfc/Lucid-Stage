//! 曲解析: Lucid の解析エンジン（lucid-core）で Visual Score を作り、キャッシュする。

use std::path::{Path, PathBuf};

use lucid_core::VisualScore;
use lucid_core::decode::DecodedAudio;
use lucid_core::lyrics::{self, LyricsSource};
use renderer::Pcm16Audio;
use tracing::info;

/// キャッシュのキー: パス・サイズ・更新時刻・譜面の版・LRC。
fn cache_key(audio: &Path, lrc: Option<&Path>) -> String {
    let stamp = |p: &Path| {
        std::fs::metadata(p)
            .map(|m| {
                let mtime = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs());
                format!("{}-{mtime:?}", m.len())
            })
            .unwrap_or_default()
    };
    let s = format!(
        "{}|{}|{}|{}|v{}",
        audio.display(),
        stamp(audio),
        lrc.map(|p| p.display().to_string()).unwrap_or_default(),
        lrc.map(stamp).unwrap_or_default(),
        lucid_core::score::SCORE_VERSION
    );
    // FNV-1a
    let h = s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    });
    format!("{h:016x}")
}

/// LRC を読む（UTF-8 で読めなければ Shift_JIS）。
fn load_lrc(path: &Path) -> Result<Vec<lyrics::lrc::LrcLine>, String> {
    let bytes =
        std::fs::read(path).map_err(|e| format!("LRC を読めません ({}): {e}", path.display()))?;
    let text = match std::str::from_utf8(&bytes) {
        Ok(s) => s.trim_start_matches('\u{feff}').to_string(),
        Err(_) => encoding_rs::SHIFT_JIS.decode(&bytes).0.into_owned(),
    };
    lyrics::lrc::parse(&text).ok_or_else(|| format!("時刻付きの行がありません: {}", path.display()))
}

/// 譜面の歌詞を LRC で差し替え、演出を組み直す。
pub fn with_lrc(score: VisualScore, lrc: &Path) -> Result<VisualScore, String> {
    let lines = load_lrc(lrc)?;
    let origin = format!(
        "file:{}",
        lrc.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    );
    let an = lyrics::analyze(LyricsSource::Synced { lines, origin }, score.music.duration);
    Ok(lucid_core::director::direct(
        &score.meta,
        score.music,
        Some(an),
    ))
}

/// 解析済みならキャッシュから、無ければ解析して保存する。デコード済みの音声と、キャッシュを使ったかも返す。
pub fn analyze_cached(
    audio: &Path,
    lrc: Option<&Path>,
    cache_dir: &Path,
) -> Result<(DecodedAudio, VisualScore, bool), String> {
    let cache: PathBuf = cache_dir.join(format!("score-{}.json", cache_key(audio, lrc)));
    if let Ok(text) = std::fs::read_to_string(&cache)
        && let Ok(score) = serde_json::from_str::<VisualScore>(&text)
        && score.version == lucid_core::score::SCORE_VERSION
    {
        info!(cache = %cache.display(), "曲解析のキャッシュを使います");
        let decoded = lucid_core::decode::decode_file(audio).map_err(|e| format!("{e:#}"))?;
        return Ok((decoded, score, true));
    }
    info!(audio = %audio.display(), "曲を解析しています（初回のみ）");
    let opts = lucid_core::BuildOptions { offline: true };
    let (decoded, mut score) = lucid_core::build(audio, &opts, |p| tracing::debug!(?p, "analysis"))
        .map_err(|e| format!("{e:#}"))?;
    if let Some(lrc) = lrc {
        score = with_lrc(score, lrc)?;
    }
    if std::fs::create_dir_all(cache_dir).is_ok()
        && let Ok(json) = serde_json::to_string(&score)
    {
        let _ = std::fs::write(&cache, json);
    }
    Ok((decoded, score, false))
}

/// MP4 に入れる 16bit PCM。
pub fn to_pcm16(d: &DecodedAudio) -> Pcm16Audio {
    Pcm16Audio {
        sample_rate: d.sample_rate,
        channels: d.channels as u16,
        samples: d
            .samples
            .iter()
            .map(|&s| (s.clamp(-1.0, 1.0) * 32767.0) as i16)
            .collect(),
    }
}
