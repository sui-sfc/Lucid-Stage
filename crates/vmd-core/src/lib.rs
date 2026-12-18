//! VMD Core: MMD カメラ VMD ファイルのバイナリ解析と検証。
//!
//! レンダリングエンジンや GUI に依存せず、VMD 0002 形式からカメラキーフレームを安全に抽出する。

pub mod error;
pub mod parser;

pub use error::{CameraChannel, VmdError};
pub use parser::{
    BONE_FRAME_SIZE, CAMERA_FRAME_SIZE, FACE_FRAME_SIZE, HEADER_SIZE, MIN_HEADER_SIZE,
    MODEL_NAME_SIZE, ParseOptions, VMD_HEADER_0002, encode_vmd_camera_bytes,
    parse_vmd_camera_bytes, parse_vmd_camera_file, write_vmd_camera_file,
};

/// VMD の線形補間（デフォルト）24-byte パラメータ。
/// 各チャンネル `[x1=20, x2=107, y1=20, y2=107]` が MMD の標準線形補間。
pub const LINEAR_INTERPOLATION: [u8; 24] = [
    20, 107, 20, 107, // X
    20, 107, 20, 107, // Y
    20, 107, 20, 107, // Z
    20, 107, 20, 107, // Rotation
    20, 107, 20, 107, // Distance
    20, 107, 20, 107, // ViewAngle
];

/// 1 チャンネル分のベジェ制御点 (MMD の整数表現 `0..=127`)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BezierControlPoints {
    pub x1: u8,
    pub y1: u8,
    pub x2: u8,
    pub y2: u8,
}

impl BezierControlPoints {
    /// 線形補間の制御点 `(20, 20) - (107, 107)`。
    pub const LINEAR: Self = Self {
        x1: 20,
        y1: 20,
        x2: 107,
        y2: 107,
    };
}

/// カメラキーフレーム 1 件（VMD 61 bytes に 1 対 1 対応）。
#[derive(Debug, Clone, PartialEq)]
pub struct CameraKeyframe {
    /// フレーム番号 (30fps 基準の整数フレーム)。
    pub frame_number: u32,
    /// 注視点からカメラまでの距離（MMD では通常負値が手前方向）。
    pub distance: f32,
    /// カメラ注視点のワールド座標 (MMD 左手系 `[x, y, z]`)。
    pub position: [f32; 3],
    /// カメラ回転角 (MMD オイラー角 `[x, y, z]`、単位はラジアン)。
    pub rotation: [f32; 3],
    /// チャンネル別ベジェ補間パラメータ 24 bytes (生データをそのまま保持)。
    pub interpolation: [u8; 24],
    /// 視野角 (整数度、通常 1..=179)。
    pub view_angle: u32,
    /// パースペクティブ設定 (MMD では 0 = 透視投影 ON, 1 = OFF)。
    pub perspective: u8,
}

impl CameraKeyframe {
    /// 指定チャンネルのベジェ制御点を取得する。
    ///
    /// VMD カメラの 24 bytes は 6 チャンネル × 4 bytes で、
    /// 各チャンネル `[x1, x2, y1, y2]` の順に格納されている。
    pub fn channel_bezier(&self, channel: CameraChannel) -> BezierControlPoints {
        let base = match channel {
            CameraChannel::PositionX => 0,
            CameraChannel::PositionY => 4,
            CameraChannel::PositionZ => 8,
            CameraChannel::Rotation => 12,
            CameraChannel::Distance => 16,
            CameraChannel::ViewAngle => 20,
        };
        BezierControlPoints {
            x1: self.interpolation[base],
            x2: self.interpolation[base + 1],
            y1: self.interpolation[base + 2],
            y2: self.interpolation[base + 3],
        }
    }

    /// MMD 互換の透視投影フラグ (`0` が ON、`0` 以外が OFF)。
    pub fn is_perspective(&self) -> bool {
        self.perspective == 0
    }
}

/// 同一フレーム番号の重複キーフレームに対する採用ルール。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DuplicateFramePolicy {
    /// ファイル内で先に出現したキーフレームを採用する。
    KeepFirst,
    /// ファイル内で後に出現したキーフレームを採用する。
    KeepLast,
}

/// VMD 解析時に検出された非致命的な警告。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VmdWarning {
    DuplicateFrame {
        frame_number: u32,
        policy: DuplicateFramePolicy,
    },
    UnexpectedPerspectiveValue {
        keyframe_index: usize,
        frame_number: u32,
        value: u8,
    },
}

impl std::fmt::Display for VmdWarning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DuplicateFrame {
                frame_number,
                policy,
            } => write!(
                f,
                "duplicate camera keyframe detected at frame {frame_number} (resolved with {policy:?})"
            ),
            Self::UnexpectedPerspectiveValue {
                keyframe_index,
                frame_number,
                value,
            } => write!(
                f,
                "unexpected perspective byte {value} at camera keyframe #{keyframe_index} (frame {frame_number}); expected 0 or 1"
            ),
        }
    }
}

/// VMD ヘッダーおよび先行セクションのメタ情報。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VmdHeaderInfo {
    pub format_id: String,
    pub model_name_raw: [u8; MODEL_NAME_SIZE],
    pub model_name_lossy: String,
    pub bone_frame_count: u32,
    pub face_frame_count: u32,
    pub raw_camera_frame_count: u32,
}

/// 解析・ソート済みの VMD カメラモーションデータ。
#[derive(Debug, Clone, PartialEq)]
pub struct VmdCameraMotion {
    pub source_name: Option<String>,
    pub header: VmdHeaderInfo,
    /// フレーム番号昇順でソート済みのカメラキーフレーム列。
    pub keyframes: Vec<CameraKeyframe>,
    /// 解析中に検出された警告（重複フレーム等）。
    pub warnings: Vec<VmdWarning>,
}

impl VmdCameraMotion {
    /// 最初のキーフレーム番号。
    pub fn first_frame(&self) -> Option<u32> {
        self.keyframes.first().map(|kf| kf.frame_number)
    }

    /// 最後のキーフレーム番号。
    pub fn last_frame(&self) -> Option<u32> {
        self.keyframes.last().map(|kf| kf.frame_number)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_keyframe(frame: u32) -> CameraKeyframe {
        CameraKeyframe {
            frame_number: frame,
            distance: -45.0,
            position: [1.0, 10.0, -2.5],
            rotation: [0.1, 0.2, 0.3],
            interpolation: LINEAR_INTERPOLATION,
            view_angle: 30,
            perspective: 0,
        }
    }

    #[test]
    fn tc001_tc002_roundtrip_and_sorting() {
        let frames = vec![sample_keyframe(60), sample_keyframe(0), sample_keyframe(30)];
        let bytes = encode_vmd_camera_bytes(&frames);
        let parsed = parse_vmd_camera_bytes(&bytes, ParseOptions::default()).unwrap();

        assert_eq!(parsed.header.format_id, "Vocaloid Motion Data 0002");
        assert_eq!(parsed.keyframes.len(), 3);
        assert_eq!(parsed.first_frame(), Some(0));
        assert_eq!(parsed.last_frame(), Some(60));
        assert_eq!(
            parsed
                .keyframes
                .iter()
                .map(|k| k.frame_number)
                .collect::<Vec<_>>(),
            vec![0, 30, 60]
        );
        assert!(parsed.warnings.is_empty());
    }

    #[test]
    fn skips_preceding_bone_and_face_sections() {
        let mut data = Vec::new();
        let mut header = [0u8; HEADER_SIZE];
        header[..VMD_HEADER_0002.len()].copy_from_slice(VMD_HEADER_0002);
        data.extend_from_slice(&header);
        data.extend_from_slice(&[0u8; MODEL_NAME_SIZE]);

        // 2 bone frames (2 * 111 bytes)
        data.extend_from_slice(&2u32.to_le_bytes());
        data.extend_from_slice(&vec![0xAA; 2 * BONE_FRAME_SIZE]);

        // 3 face frames (3 * 23 bytes)
        data.extend_from_slice(&3u32.to_le_bytes());
        data.extend_from_slice(&vec![0xBB; 3 * FACE_FRAME_SIZE]);

        // 1 camera frame
        data.extend_from_slice(&1u32.to_le_bytes());
        let kf = sample_keyframe(15);
        data.extend_from_slice(&kf.frame_number.to_le_bytes());
        data.extend_from_slice(&kf.distance.to_le_bytes());
        for v in kf.position {
            data.extend_from_slice(&v.to_le_bytes());
        }
        for v in kf.rotation {
            data.extend_from_slice(&v.to_le_bytes());
        }
        data.extend_from_slice(&kf.interpolation);
        data.extend_from_slice(&kf.view_angle.to_le_bytes());
        data.push(kf.perspective);

        let parsed = parse_vmd_camera_bytes(&data, ParseOptions::default()).unwrap();
        assert_eq!(parsed.header.bone_frame_count, 2);
        assert_eq!(parsed.header.face_frame_count, 3);
        assert_eq!(parsed.keyframes, vec![kf]);
    }

    #[test]
    fn detects_duplicate_frames_with_warning() {
        let mut k1 = sample_keyframe(10);
        k1.distance = -30.0;
        let mut k2 = sample_keyframe(10);
        k2.distance = -50.0;
        let bytes = encode_vmd_camera_bytes(&[k1.clone(), k2.clone()]);

        let keep_last = parse_vmd_camera_bytes(
            &bytes,
            ParseOptions {
                duplicate_policy: DuplicateFramePolicy::KeepLast,
            },
        )
        .unwrap();
        assert_eq!(keep_last.keyframes.len(), 1);
        assert_eq!(keep_last.keyframes[0].distance, -50.0);
        assert_eq!(keep_last.warnings.len(), 1);

        let keep_first = parse_vmd_camera_bytes(
            &bytes,
            ParseOptions {
                duplicate_policy: DuplicateFramePolicy::KeepFirst,
            },
        )
        .unwrap();
        assert_eq!(keep_first.keyframes.len(), 1);
        assert_eq!(keep_first.keyframes[0].distance, -30.0);
        assert_eq!(keep_first.warnings.len(), 1);
    }

    #[test]
    fn tc013_rejects_corrupted_and_invalid_vmd_without_panic() {
        // File too small
        assert!(matches!(
            parse_vmd_camera_bytes(&[0u8; 10], ParseOptions::default()),
            Err(VmdError::FileTooSmall { .. })
        ));

        // Unsupported header (VMD 0001)
        let mut bad_header = vec![0u8; 64];
        bad_header[..25].copy_from_slice(b"Vocaloid Motion Data file");
        assert!(matches!(
            parse_vmd_camera_bytes(&bad_header, ParseOptions::default()),
            Err(VmdError::UnsupportedHeader { .. })
        ));

        // No camera data
        let empty_cam = encode_vmd_camera_bytes(&[]);
        assert!(matches!(
            parse_vmd_camera_bytes(&empty_cam, ParseOptions::default()),
            Err(VmdError::NoCameraData)
        ));

        // Truncated camera frame
        let full = encode_vmd_camera_bytes(&[sample_keyframe(0)]);
        let truncated = &full[..HEADER_SIZE + MODEL_NAME_SIZE + 12 + 20];
        assert!(matches!(
            parse_vmd_camera_bytes(truncated, ParseOptions::default()),
            Err(VmdError::CorruptedSection {
                section: "camera_frames",
                ..
            })
        ));

        // Huge bogus count (overflow / OOM defense)
        let mut bogus = Vec::new();
        let mut header = [0u8; HEADER_SIZE];
        header[..VMD_HEADER_0002.len()].copy_from_slice(VMD_HEADER_0002);
        bogus.extend_from_slice(&header);
        bogus.extend_from_slice(&[0u8; MODEL_NAME_SIZE]);
        bogus.extend_from_slice(&u32::MAX.to_le_bytes()); // bone_count = u32::MAX
        assert!(matches!(
            parse_vmd_camera_bytes(&bogus, ParseOptions::default()),
            Err(VmdError::CorruptedSection {
                section: "bone_frames",
                ..
            })
        ));

        // NaN float
        let mut nan_kf = sample_keyframe(5);
        nan_kf.position[1] = f32::NAN;
        let nan_bytes = encode_vmd_camera_bytes(&[nan_kf]);
        assert!(matches!(
            parse_vmd_camera_bytes(&nan_bytes, ParseOptions::default()),
            Err(VmdError::InvalidFloat {
                frame_number: 5,
                field: "position.y",
                ..
            })
        ));

        // Invalid interpolation byte (> 127)
        let mut bad_interp = sample_keyframe(12);
        bad_interp.interpolation[13] = 200; // Rotation channel
        let bad_interp_bytes = encode_vmd_camera_bytes(&[bad_interp]);
        assert!(matches!(
            parse_vmd_camera_bytes(&bad_interp_bytes, ParseOptions::default()),
            Err(VmdError::InvalidInterpolation {
                frame_number: 12,
                channel: CameraChannel::Rotation,
                byte_index: 13,
                value: 200,
                ..
            })
        ));
    }

    #[test]
    fn tc014_handles_long_vmd_many_keyframes() {
        let frames: Vec<CameraKeyframe> = (0..10_000).map(sample_keyframe).collect();
        let bytes = encode_vmd_camera_bytes(&frames);
        let parsed = parse_vmd_camera_bytes(&bytes, ParseOptions::default()).unwrap();
        assert_eq!(parsed.keyframes.len(), 10_000);
        assert_eq!(parsed.first_frame(), Some(0));
        assert_eq!(parsed.last_frame(), Some(9_999));
    }
}
