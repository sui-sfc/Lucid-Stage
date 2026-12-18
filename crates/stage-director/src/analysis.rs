//! 曲解析: Lucid の解析エンジン（lucid-core）で Visual Score を作り、プロジェクトの隣にキャッシュする。

use std::path::{Path, PathBuf};

use anyhow::Result;
use lucid_core::VisualScore;
use lucid_core::lyrics::{self, LyricsSource};
use tracing::info;

/// キャッシュのキー: パス・サイズ・更新時刻・譜面の版・LRC。
fn cache_key(audio: &Path, lrc: Option<&Path>) -> String {
    let stamp = |p: &Path| {
        std::fs::metadata(p)
            .map(|m| {
                format!(
                    "{}-{:?}",
                    m.len(),
                    m.modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_secs())
                )
            })
            .unwrap_or_default()
    };
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let s = format!(
        "{}|{}|{}|{}|v{}",
        audio.display(),
        stamp(audio),
        lrc.map(|p| p.display().to_string()).unwrap_or_default(),
        lrc.map(stamp).unwrap_or_default(),
        lucid_core::score::SCORE_VERSION
    );
    for b in s.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
    }
    format!("{h:016x}")
}

/// LRC を読む（UTF-8 で読めなければ Shift_JIS）。
pub fn load_lrc(path: &Path) -> Option<Vec<lucid_core::lyrics::lrc::LrcLine>> {
    let bytes = std::fs::read(path).ok()?;
    let text = match String::from_utf8(bytes.clone()) {
        Ok(s) => s.trim_start_matches('\u{feff}').to_string(),
        Err(_) => encoding_rs::SHIFT_JIS.decode(&bytes).0.into_owned(),
    };
    lyrics::lrc::parse(&text)
}

/// 解析済みならキャッシュから、無ければ解析して保存する。PCM も返す（MP4 の音声に使う）。
pub fn analyze_cached(
    audio: &Path,
    lrc: Option<&Path>,
    cache_dir: &Path,
) -> Result<(lucid_core::decode::DecodedAudio, VisualScore)> {
    let cache: PathBuf = cache_dir.join(format!("score-{}.json", cache_key(audio, lrc)));
    if let Ok(text) = std::fs::read_to_string(&cache)
        && let Ok(score) = serde_json::from_str::<VisualScore>(&text)
        && score.version == lucid_core::score::SCORE_VERSION
    {
        info!(cache = %cache.display(), "曲解析のキャッシュを使います");
        let audio = lucid_core::decode::decode_file(audio)?;
        return Ok((audio, score));
    }
    info!(audio = %audio.display(), "曲を解析しています（初回のみ）");
    let opts = lucid_core::BuildOptions { offline: true };
    let (decoded, mut score) =
        lucid_core::build(audio, &opts, |p| tracing::debug!(?p, "analysis"))?;
    if let Some(lines) = lrc.and_then(load_lrc) {
        let origin = format!(
            "file:{}",
            lrc.and_then(Path::file_name)
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        );
        let an = lyrics::analyze(LyricsSource::Synced { lines, origin }, decoded.duration());
        score = lucid_core::director::direct(&score.meta, score.music, Some(an));
    }
    if std::fs::create_dir_all(cache_dir).is_ok() {
        let _ = std::fs::write(&cache, serde_json::to_string(&score)?);
    }
    Ok((decoded, score))
}
