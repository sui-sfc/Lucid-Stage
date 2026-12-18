use std::fs;
use std::path::Path;

use tracing::{debug, info, warn};

use crate::error::{CameraChannel, VmdError};
use crate::{
    CameraKeyframe, DuplicateFramePolicy, VmdCameraMotion, VmdHeaderInfo, VmdWarning,
};

/// VMD 0002 形式のヘッダー識別子。
pub const VMD_HEADER_0002: &[u8] = b"Vocaloid Motion Data 0002";
/// ヘッダー領域のサイズ (bytes)。
pub const HEADER_SIZE: usize = 30;
/// モデル名領域のサイズ (bytes, VMD 0002)。
pub const MODEL_NAME_SIZE: usize = 20;
/// ボーンキーフレーム 1 件のサイズ (bytes)。
pub const BONE_FRAME_SIZE: usize = 111;
/// 表情キーフレーム 1 件のサイズ (bytes)。
pub const FACE_FRAME_SIZE: usize = 23;
/// カメラキーフレーム 1 件のサイズ (bytes)。
pub const CAMERA_FRAME_SIZE: usize = 61;
/// 最小ヘッダーサイズ (Header 30 + Model Name 20)。
pub const MIN_HEADER_SIZE: usize = HEADER_SIZE + MODEL_NAME_SIZE;

/// パーサーの設定オプション。
#[derive(Debug, Clone, Copy)]
pub struct ParseOptions {
    /// 同一フレーム番号の重複キーフレームを検出した際の採用ルール。
    pub duplicate_policy: DuplicateFramePolicy,
}

impl Default for ParseOptions {
    fn default() -> Self {
        Self {
            duplicate_policy: DuplicateFramePolicy::KeepLast,
        }
    }
}

struct BinaryCursor<'a> {
    data: &'a [u8],
    offset: usize,
}

impl<'a> BinaryCursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, offset: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.offset)
    }

    fn read_bytes(&mut self, len: usize, section: &'static str) -> Result<&'a [u8], VmdError> {
        let end = self.offset.checked_add(len).ok_or_else(|| {
            VmdError::CorruptedSection {
                section,
                offset: self.offset,
                reason: format!("offset overflow while reading {len} bytes"),
            }
        })?;
        if end > self.data.len() {
            return Err(VmdError::CorruptedSection {
                section,
                offset: self.offset,
                reason: format!(
                    "unexpected EOF: need {len} bytes, only {} bytes remaining",
                    self.remaining()
                ),
            });
        }
        let slice = &self.data[self.offset..end];
        self.offset = end;
        Ok(slice)
    }

    fn read_u8(&mut self, section: &'static str) -> Result<u8, VmdError> {
        Ok(self.read_bytes(1, section)?[0])
    }

    fn read_u32_le(&mut self, section: &'static str) -> Result<u32, VmdError> {
        let b = self.read_bytes(4, section)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_f32_le(&mut self, section: &'static str) -> Result<f32, VmdError> {
        let b = self.read_bytes(4, section)?;
        Ok(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn skip_records(
        &mut self,
        count: u32,
        record_size: usize,
        section: &'static str,
    ) -> Result<(), VmdError> {
        let total_bytes = (count as usize).checked_mul(record_size).ok_or_else(|| {
            VmdError::CorruptedSection {
                section,
                offset: self.offset,
                reason: format!(
                    "record count {count} * {record_size} bytes overflows addressable memory"
                ),
            }
        })?;
        if total_bytes > self.remaining() {
            return Err(VmdError::CorruptedSection {
                section,
                offset: self.offset,
                reason: format!(
                    "section declares {count} records ({total_bytes} bytes), exceeding remaining {} bytes",
                    self.remaining()
                ),
            });
        }
        self.offset += total_bytes;
        Ok(())
    }
}

/// ファイルパスから VMD カメラモーションを読み込む。
pub fn parse_vmd_camera_file(
    path: impl AsRef<Path>,
    options: ParseOptions,
) -> Result<VmdCameraMotion, VmdError> {
    let path_ref = path.as_ref();
    let bytes = fs::read(path_ref).map_err(|source| VmdError::Io {
        path: path_ref.to_path_buf(),
        source,
    })?;
    let mut motion = parse_vmd_camera_bytes(&bytes, options)?;
    motion.source_name = path_ref
        .file_name()
        .map(|s| s.to_string_lossy().into_owned());
    info!(
        file = %path_ref.display(),
        keyframes = motion.keyframes.len(),
        first_frame = ?motion.first_frame(),
        last_frame = ?motion.last_frame(),
        warnings = motion.warnings.len(),
        "Loaded VMD camera motion"
    );
    Ok(motion)
}

/// バイト列から VMD カメラモーションを解析する。
pub fn parse_vmd_camera_bytes(
    data: &[u8],
    options: ParseOptions,
) -> Result<VmdCameraMotion, VmdError> {
    if data.len() < MIN_HEADER_SIZE {
        return Err(VmdError::FileTooSmall {
            actual: data.len(),
            min_required: MIN_HEADER_SIZE,
        });
    }

    let mut cursor = BinaryCursor::new(data);

    // 1. Header (30 bytes)
    let header_bytes = cursor.read_bytes(HEADER_SIZE, "header")?;
    let header_str = trim_nul_ascii(header_bytes);
    if !header_bytes.starts_with(VMD_HEADER_0002) {
        return Err(VmdError::UnsupportedHeader { found: header_str });
    }

    // 2. Model Name (20 bytes)
    let model_name_bytes = cursor.read_bytes(MODEL_NAME_SIZE, "model_name")?;
    let mut model_name_raw = [0u8; MODEL_NAME_SIZE];
    model_name_raw.copy_from_slice(model_name_bytes);
    let model_name_lossy = trim_nul_ascii(model_name_bytes);

    // 3. Bone section (skip)
    if cursor.remaining() < 4 {
        return Err(VmdError::CorruptedSection {
            section: "bone_count",
            offset: cursor.offset,
            reason: "missing bone keyframe count".to_string(),
        });
    }
    let bone_count = cursor.read_u32_le("bone_count")?;
    cursor.skip_records(bone_count, BONE_FRAME_SIZE, "bone_frames")?;

    // 4. Face section (skip)
    if cursor.remaining() < 4 {
        return Err(VmdError::CorruptedSection {
            section: "face_count",
            offset: cursor.offset,
            reason: "missing face keyframe count".to_string(),
        });
    }
    let face_count = cursor.read_u32_le("face_count")?;
    cursor.skip_records(face_count, FACE_FRAME_SIZE, "face_frames")?;

    // 5. Camera section
    if cursor.remaining() == 0 {
        return Err(VmdError::NoCameraData);
    }
    if cursor.remaining() < 4 {
        return Err(VmdError::CorruptedSection {
            section: "camera_count",
            offset: cursor.offset,
            reason: "truncated camera keyframe count".to_string(),
        });
    }
    let camera_count = cursor.read_u32_le("camera_count")?;
    if camera_count == 0 {
        return Err(VmdError::NoCameraData);
    }

    let required_camera_bytes =
        (camera_count as usize)
            .checked_mul(CAMERA_FRAME_SIZE)
            .ok_or_else(|| VmdError::CorruptedSection {
                section: "camera_frames",
                offset: cursor.offset,
                reason: format!("camera count {camera_count} overflows size calculation"),
            })?;
    if required_camera_bytes > cursor.remaining() {
        return Err(VmdError::CorruptedSection {
            section: "camera_frames",
            offset: cursor.offset,
            reason: format!(
                "camera section declares {camera_count} frames ({required_camera_bytes} bytes), exceeding remaining {} bytes",
                cursor.remaining()
            ),
        });
    }

    let mut raw_keyframes = Vec::with_capacity(camera_count as usize);
    let mut warnings = Vec::new();

    for idx in 0..(camera_count as usize) {
        let frame_number = cursor.read_u32_le("camera_frames")?;
        let distance = cursor.read_f32_le("camera_frames")?;
        let pos_x = cursor.read_f32_le("camera_frames")?;
        let pos_y = cursor.read_f32_le("camera_frames")?;
        let pos_z = cursor.read_f32_le("camera_frames")?;
        let rot_x = cursor.read_f32_le("camera_frames")?;
        let rot_y = cursor.read_f32_le("camera_frames")?;
        let rot_z = cursor.read_f32_le("camera_frames")?;

        let interp_slice = cursor.read_bytes(24, "camera_frames")?;
        let mut interpolation = [0u8; 24];
        interpolation.copy_from_slice(interp_slice);

        let view_angle = cursor.read_u32_le("camera_frames")?;
        let perspective = cursor.read_u8("camera_frames")?;

        validate_finite(idx, frame_number, "distance", distance)?;
        validate_finite(idx, frame_number, "position.x", pos_x)?;
        validate_finite(idx, frame_number, "position.y", pos_y)?;
        validate_finite(idx, frame_number, "position.z", pos_z)?;
        validate_finite(idx, frame_number, "rotation.x", rot_x)?;
        validate_finite(idx, frame_number, "rotation.y", rot_y)?;
        validate_finite(idx, frame_number, "rotation.z", rot_z)?;

        if view_angle == 0 || view_angle >= 180 {
            return Err(VmdError::InvalidViewAngle {
                keyframe_index: idx,
                frame_number,
                value: view_angle,
            });
        }

        validate_interpolation(idx, frame_number, &interpolation)?;

        if perspective > 1 {
            let warning = VmdWarning::UnexpectedPerspectiveValue {
                keyframe_index: idx,
                frame_number,
                value: perspective,
            };
            warn!("{warning}");
            warnings.push(warning);
        }

        raw_keyframes.push(CameraKeyframe {
            frame_number,
            distance,
            position: [pos_x, pos_y, pos_z],
            rotation: [rot_x, rot_y, rot_z],
            interpolation,
            view_angle,
            perspective,
        });
    }

    // フレーム番号で安定ソートする（ファイル内の出現順を維持して重複解決に使う）
    raw_keyframes.sort_by_key(|kf| kf.frame_number);

    // 同一フレーム番号の重複を検出し、警告に記録したうえでポリシーに従い解決する
    let mut keyframes: Vec<CameraKeyframe> = Vec::with_capacity(raw_keyframes.len());
    for kf in raw_keyframes {
        if let Some(last) = keyframes.last_mut()
            && last.frame_number == kf.frame_number
        {
            let warning = VmdWarning::DuplicateFrame {
                frame_number: kf.frame_number,
                policy: options.duplicate_policy,
            };
            warn!("{warning}");
            warnings.push(warning);
            match options.duplicate_policy {
                DuplicateFramePolicy::KeepFirst => {}
                DuplicateFramePolicy::KeepLast => {
                    *last = kf;
                }
            }
            continue;
        }
        keyframes.push(kf);
    }

    let header = VmdHeaderInfo {
        format_id: header_str,
        model_name_raw,
        model_name_lossy,
        bone_frame_count: bone_count,
        face_frame_count: face_count,
        raw_camera_frame_count: camera_count,
    };

    debug!(
        header = %header.format_id,
        bone_frames = header.bone_frame_count,
        face_frames = header.face_frame_count,
        camera_frames = keyframes.len(),
        "Parsed VMD camera bytes"
    );

    Ok(VmdCameraMotion {
        source_name: None,
        header,
        keyframes,
        warnings,
    })
}

fn validate_finite(
    keyframe_index: usize,
    frame_number: u32,
    field: &'static str,
    value: f32,
) -> Result<(), VmdError> {
    if !value.is_finite() {
        return Err(VmdError::InvalidFloat {
            keyframe_index,
            frame_number,
            field,
            value,
        });
    }
    Ok(())
}

fn validate_interpolation(
    keyframe_index: usize,
    frame_number: u32,
    interpolation: &[u8; 24],
) -> Result<(), VmdError> {
    const CHANNELS: [CameraChannel; 6] = [
        CameraChannel::PositionX,
        CameraChannel::PositionY,
        CameraChannel::PositionZ,
        CameraChannel::Rotation,
        CameraChannel::Distance,
        CameraChannel::ViewAngle,
    ];
    for (byte_index, &value) in interpolation.iter().enumerate() {
        if value > 127 {
            return Err(VmdError::InvalidInterpolation {
                keyframe_index,
                frame_number,
                channel: CHANNELS[byte_index / 4],
                byte_index,
                value,
            });
        }
    }
    Ok(())
}

fn trim_nul_ascii(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// テストや検証用フィクスチャ生成のための VMD 0002 カメラバイナリエンコーダー。
pub fn encode_vmd_camera_bytes(keyframes: &[CameraKeyframe]) -> Vec<u8> {
    let mut out = Vec::with_capacity(
        HEADER_SIZE + MODEL_NAME_SIZE + 12 + keyframes.len() * CAMERA_FRAME_SIZE,
    );

    // Header (30 bytes)
    let mut header = [0u8; HEADER_SIZE];
    header[..VMD_HEADER_0002.len()].copy_from_slice(VMD_HEADER_0002);
    out.extend_from_slice(&header);

    // Model Name (20 bytes): Shift_JIS for "カメラ・照明"
    let mut model_name = [0u8; MODEL_NAME_SIZE];
    let camera_sjis: &[u8] = &[
        0x83, 0x4A, 0x83, 0x81, 0x83, 0x89, 0x81, 0x45, 0x8F, 0xC6, 0x96, 0xBE,
    ];
    model_name[..camera_sjis.len()].copy_from_slice(camera_sjis);
    out.extend_from_slice(&model_name);

    // Bone count = 0, Face count = 0
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());

    // Camera count
    out.extend_from_slice(&(keyframes.len() as u32).to_le_bytes());

    for kf in keyframes {
        out.extend_from_slice(&kf.frame_number.to_le_bytes());
        out.extend_from_slice(&kf.distance.to_le_bytes());
        for v in kf.position {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for v in kf.rotation {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&kf.interpolation);
        out.extend_from_slice(&kf.view_angle.to_le_bytes());
        out.push(kf.perspective);
    }

    // Light / Shadow / IK counts = 0
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());

    out
}

/// カメラキーフレーム列を VMD 0002 ファイルとして書き出す。
pub fn write_vmd_camera_file(
    path: impl AsRef<Path>,
    keyframes: &[CameraKeyframe],
) -> Result<(), VmdError> {
    let path_ref = path.as_ref();
    if let Some(parent) = path_ref.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|source| VmdError::Io {
            path: path_ref.to_path_buf(),
            source,
        })?;
    }
    let bytes = encode_vmd_camera_bytes(keyframes);
    fs::write(path_ref, bytes).map_err(|source| VmdError::Io {
        path: path_ref.to_path_buf(),
        source,
    })?;
    info!(
        file = %path_ref.display(),
        keyframes = keyframes.len(),
        "Wrote VMD camera file"
    );
    Ok(())
}
