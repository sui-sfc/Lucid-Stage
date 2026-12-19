use std::path::PathBuf;
use thiserror::Error;

/// VMD のチャンネル種別（補間データ異常時の特定に使用する）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraChannel {
    PositionX,
    PositionY,
    PositionZ,
    Rotation,
    Distance,
    ViewAngle,
}

impl std::fmt::Display for CameraChannel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PositionX => write!(f, "PositionX"),
            Self::PositionY => write!(f, "PositionY"),
            Self::PositionZ => write!(f, "PositionZ"),
            Self::Rotation => write!(f, "Rotation"),
            Self::Distance => write!(f, "Distance"),
            Self::ViewAngle => write!(f, "ViewAngle"),
        }
    }
}

/// VMD 読み込み・解析エラー。
#[derive(Debug, Error)]
pub enum VmdError {
    #[error("failed to open or read VMD file '{path}': {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("VMD file is too small ({actual} bytes); minimum header size is {min_required} bytes")]
    FileTooSmall { actual: usize, min_required: usize },

    #[error("unsupported VMD header '{found}'; supported format is 'Vocaloid Motion Data 0002'")]
    UnsupportedHeader { found: String },

    #[error("corrupted VMD section '{section}' at byte offset {offset}: {reason}")]
    CorruptedSection {
        section: &'static str,
        offset: usize,
        reason: String,
    },

    #[error("VMD file contains no camera keyframes")]
    NoCameraData,

    #[error(
        "invalid floating-point value in camera keyframe #{keyframe_index} (frame {frame_number}), field '{field}': {value}"
    )]
    InvalidFloat {
        keyframe_index: usize,
        frame_number: u32,
        field: &'static str,
        value: f32,
    },

    #[error(
        "invalid view angle in camera keyframe #{keyframe_index} (frame {frame_number}): {value} deg (expected 1..=179)"
    )]
    InvalidViewAngle {
        keyframe_index: usize,
        frame_number: u32,
        value: u32,
    },

    #[error(
        "invalid interpolation value in camera keyframe #{keyframe_index} (frame {frame_number}), channel {channel}, byte index {byte_index}: {value} (expected 0..=127)"
    )]
    InvalidInterpolation {
        keyframe_index: usize,
        frame_number: u32,
        channel: CameraChannel,
        byte_index: usize,
        value: u8,
    },
}
