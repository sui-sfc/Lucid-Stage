use std::path::PathBuf;
use thiserror::Error;

/// 曲解析・LRC・キャッシュ処理のエラー。
#[derive(Debug, Error)]
pub enum ScoreError {
    #[error("failed to read file '{path}': {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to decode audio '{path}': {reason}")]
    AudioDecode { path: PathBuf, reason: String },

    #[error("audio file '{path}' contains no decodable audio samples")]
    EmptyAudio { path: PathBuf },

    #[error("failed to parse LRC file '{path}': no valid timestamped lines found")]
    InvalidLrc { path: PathBuf },

    #[error("failed to serialize or deserialize stage score cache: {0}")]
    CacheJson(#[from] serde_json::Error),
}
