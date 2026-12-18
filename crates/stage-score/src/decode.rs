//! Symphonia による音声デコード（MP3 / FLAC / WAV / OGG / AAC）。

use std::fs::File;
use std::path::Path;

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_NULL, DecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use crate::error::ScoreError;

/// デコード済み音声データ（インターリーブ `f32`, `-1.0..=1.0`）。
#[derive(Debug, Clone)]
pub struct DecodedAudio {
    pub sample_rate: u32,
    pub channels: u16,
    pub samples: Vec<f32>,
}

impl DecodedAudio {
    /// 曲の総再生時間（秒）。
    pub fn duration_secs(&self) -> f64 {
        if self.sample_rate == 0 || self.channels == 0 {
            return 0.0;
        }
        (self.samples.len() / usize::from(self.channels)) as f64 / f64::from(self.sample_rate)
    }

    /// 解析用のモノラルダウンミックスを生成する。
    pub fn to_mono(&self) -> Vec<f32> {
        let ch = usize::from(self.channels).max(1);
        if ch == 1 {
            return self.samples.clone();
        }
        let inv = 1.0 / (ch as f32);
        self.samples
            .chunks_exact(ch)
            .map(|frame| frame.iter().copied().sum::<f32>() * inv)
            .collect()
    }

    /// MP4 音声 mux (Media Foundation AAC 等) 向けのインターリーブ i16 PCM を返す。
    pub fn to_pcm16(&self) -> Vec<i16> {
        self.samples
            .iter()
            .map(|&s| (s.clamp(-1.0, 1.0) * 32767.0).round() as i16)
            .collect()
    }
}

/// 音声ファイルをデコードして `DecodedAudio` を返す。
pub fn decode_audio_file(path: impl AsRef<Path>) -> Result<DecodedAudio, ScoreError> {
    let path_ref = path.as_ref();
    let file = File::open(path_ref).map_err(|source| ScoreError::Io {
        path: path_ref.to_path_buf(),
        source,
    })?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    let mut hint = Hint::new();
    if let Some(ext) = path_ref.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|e| ScoreError::AudioDecode {
            path: path_ref.to_path_buf(),
            reason: e.to_string(),
        })?;

    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| ScoreError::AudioDecode {
            path: path_ref.to_path_buf(),
            reason: "no supported audio track found".to_string(),
        })?;

    let track_id = track.id;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| ScoreError::AudioDecode {
            path: path_ref.to_path_buf(),
            reason: e.to_string(),
        })?;

    let mut sample_rate = track.codec_params.sample_rate.unwrap_or(0);
    let mut channels = track
        .codec_params
        .channels
        .map(|c| c.count() as u16)
        .unwrap_or(0);
    let mut samples: Vec<f32> = Vec::new();
    let mut sample_buf: Option<SampleBuffer<f32>> = None;

    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymphoniaError::IoError(err))
                if err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(e) => {
                return Err(ScoreError::AudioDecode {
                    path: path_ref.to_path_buf(),
                    reason: e.to_string(),
                });
            }
        };

        if packet.track_id() != track_id {
            continue;
        }

        match decoder.decode(&packet) {
            Ok(decoded) => {
                let spec = *decoded.spec();
                if sample_rate == 0 {
                    sample_rate = spec.rate;
                }
                if channels == 0 {
                    channels = spec.channels.count() as u16;
                }
                let needed = decoded.capacity() as u64;
                let buf = match &mut sample_buf {
                    Some(b) if b.capacity() >= decoded.frames() * spec.channels.count() => b,
                    slot => {
                        *slot = Some(SampleBuffer::<f32>::new(needed, spec));
                        slot.as_mut().unwrap()
                    }
                };
                buf.copy_interleaved_ref(decoded);
                samples.extend_from_slice(buf.samples());
            }
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(SymphoniaError::IoError(_)) => break,
            Err(e) => {
                return Err(ScoreError::AudioDecode {
                    path: path_ref.to_path_buf(),
                    reason: e.to_string(),
                });
            }
        }
    }

    if samples.is_empty() || sample_rate == 0 || channels == 0 {
        return Err(ScoreError::EmptyAudio {
            path: path_ref.to_path_buf(),
        });
    }

    Ok(DecodedAudio {
        sample_rate,
        channels,
        samples,
    })
}
