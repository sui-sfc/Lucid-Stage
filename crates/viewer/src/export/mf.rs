//! Media Foundation の Sink Writer で MP4 (H.264 + AAC) を書く（Lucid と同じ実装）。
//! `MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS` で GPU のハードウェアエンコーダーがあればそれを使う。

use super::{Pcm16, Sink};
use std::path::Path;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::core::{GUID, HSTRING};

const HNS: i64 = 10_000_000;

fn err(what: &str) -> impl Fn(windows::core::Error) -> String + '_ {
    move |e| format!("{what}: {e}")
}

pub struct MfSink {
    writer: IMFSinkWriter,
    video: u32,
    audio: Option<u32>,
    frame: u64,
    fps: u32,
    pcm: Option<Pcm16>,
    audio_pos: usize,
    _mf: MfGuard,
}

struct MfGuard;

impl MfGuard {
    fn new() -> Result<Self, String> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED)
                .ok()
                .map_err(err("COM を初期化できません"))?;
            if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
                CoUninitialize();
                return Err(format!("Media Foundation を初期化できません: {e}"));
            }
        }
        Ok(Self)
    }
}

impl Drop for MfGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}

impl MfSink {
    pub fn new(
        out: &Path,
        w: u32,
        h: u32,
        fps: u32,
        bitrate: u32,
        pcm: Option<Pcm16>,
    ) -> Result<Self, String> {
        let mf = MfGuard::new()?;
        unsafe {
            let mut attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attrs, 2).map_err(err("属性を作れません"))?;
            let attrs = attrs.ok_or("属性を作れません")?;
            attrs
                .SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)
                .map_err(err("属性"))?;
            attrs
                .SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)
                .map_err(err("属性"))?;
            let writer = MFCreateSinkWriterFromURL(&HSTRING::from(out.as_os_str()), None, &attrs)
                .map_err(err("出力ファイルを作れません"))?;

            let vout = video_type(MFVideoFormat_H264, w, h, fps).map_err(err("映像形式"))?;
            vout.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)
                .map_err(err("映像形式"))?;
            vout.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)
                .map_err(err("映像形式"))?;
            let video = writer
                .AddStream(&vout)
                .map_err(err("H.264 で書き出せません"))?;
            let vin = video_type(MFVideoFormat_NV12, w, h, fps).map_err(err("映像形式"))?;
            vin.SetUINT32(&MF_MT_DEFAULT_STRIDE, w)
                .map_err(err("映像形式"))?;
            vin.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)
                .map_err(err("映像形式"))?;
            writer.SetInputMediaType(video, &vin, None).map_err(err(
                "H.264 のエンコーダーがこの解像度・fps に対応していません",
            ))?;

            let audio = match &pcm {
                Some(pcm) if !pcm.samples.is_empty() => {
                    let aout = MFCreateMediaType().map_err(err("音声形式"))?;
                    aout.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
                        .map_err(err("音声形式"))?;
                    aout.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)
                        .map_err(err("音声形式"))?;
                    aout.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)
                        .map_err(err("音声形式"))?;
                    aout.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, pcm.rate)
                        .map_err(err("音声形式"))?;
                    aout.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, pcm.channels)
                        .map_err(err("音声形式"))?;
                    aout.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 24_000)
                        .map_err(err("音声形式"))?;
                    let audio = writer
                        .AddStream(&aout)
                        .map_err(err("AAC で書き出せません"))?;
                    let ain = MFCreateMediaType().map_err(err("音声形式"))?;
                    ain.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
                        .map_err(err("音声形式"))?;
                    ain.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)
                        .map_err(err("音声形式"))?;
                    ain.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)
                        .map_err(err("音声形式"))?;
                    ain.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, pcm.rate)
                        .map_err(err("音声形式"))?;
                    ain.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, pcm.channels)
                        .map_err(err("音声形式"))?;
                    ain.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, pcm.channels * 2)
                        .map_err(err("音声形式"))?;
                    ain.SetUINT32(
                        &MF_MT_AUDIO_AVG_BYTES_PER_SECOND,
                        pcm.rate * pcm.channels * 2,
                    )
                    .map_err(err("音声形式"))?;
                    writer
                        .SetInputMediaType(audio, &ain, None)
                        .map_err(err("音声のエンコーダーを準備できません"))?;
                    Some(audio)
                }
                _ => None,
            };
            writer
                .BeginWriting()
                .map_err(err("書き出しを始められません"))?;
            Ok(Self {
                writer,
                video,
                audio,
                frame: 0,
                fps,
                pcm,
                audio_pos: 0,
                _mf: mf,
            })
        }
    }

    fn write_audio_until(&mut self, until: i64) -> Result<(), String> {
        let (Some(stream), Some(pcm)) = (self.audio, &self.pcm) else {
            return Ok(());
        };
        let ch = pcm.channels as usize;
        let total = pcm.samples.len() / ch;
        let end = ((until as i128 * pcm.rate as i128 / HNS as i128) as usize).min(total);
        while self.audio_pos < end {
            let n = (end - self.audio_pos).min(pcm.rate as usize);
            let data = &pcm.samples[self.audio_pos * ch..(self.audio_pos + n) * ch];
            let bytes: &[u8] = bytemuck::cast_slice(data);
            let t = self.audio_pos as i64 * HNS / pcm.rate as i64;
            let d = n as i64 * HNS / pcm.rate as i64;
            unsafe {
                write(&self.writer, stream, bytes, t, d)
                    .map_err(err("音声のエンコードに失敗しました"))?
            };
            self.audio_pos += n;
        }
        Ok(())
    }
}

impl Sink for MfSink {
    fn video(&mut self, nv12: &[u8]) -> Result<(), String> {
        let fps = self.fps as i64;
        let t = self.frame as i64 * HNS / fps;
        let next = (self.frame as i64 + 1) * HNS / fps;
        unsafe {
            write(&self.writer, self.video, nv12, t, next - t)
                .map_err(err("映像のエンコードに失敗しました"))?
        };
        self.frame += 1;
        self.write_audio_until(next)
    }

    fn finish(mut self: Box<Self>) -> Result<(), String> {
        self.write_audio_until(i64::MAX / 2)?;
        unsafe {
            self.writer
                .Finalize()
                .map_err(err("ファイルを閉じられません"))?
        };
        Ok(())
    }
}

unsafe fn video_type(
    subtype: GUID,
    w: u32,
    h: u32,
    fps: u32,
) -> windows::core::Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, &subtype)?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, ((w as u64) << 32) | h as u64)?;
        t.SetUINT64(&MF_MT_FRAME_RATE, ((fps as u64) << 32) | 1)?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)?;
        t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        Ok(t)
    }
}

unsafe fn write(
    writer: &IMFSinkWriter,
    stream: u32,
    bytes: &[u8],
    time: i64,
    duration: i64,
) -> windows::core::Result<()> {
    unsafe {
        let buf = MFCreateMemoryBuffer(bytes.len() as u32)?;
        let mut ptr = std::ptr::null_mut();
        buf.Lock(&mut ptr, None, None)?;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
        buf.Unlock()?;
        buf.SetCurrentLength(bytes.len() as u32)?;
        let sample = MFCreateSample()?;
        sample.AddBuffer(&buf)?;
        sample.SetSampleTime(time)?;
        sample.SetSampleDuration(duration)?;
        writer.WriteSample(stream, &sample)?;
        Ok(())
    }
}
