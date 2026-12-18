//! Windows Media Foundation によるネイティブ MP4 (H.264 + 任意 AAC) エンコーダー。
//!
//! `sui-sfc/Lucid` の `export/mf.rs` を継承し、外部 `ffmpeg.exe` なしで
//! Windows 10/11 のハードウェア / ソフトウェア H.264 エンコーダーを利用する。

use std::path::Path;

use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::core::{GUID, HSTRING};

use crate::RendererError;
use crate::export::{Pcm16Audio, VideoSink, rgba8_to_nv12_bt709};

const HNS: i64 = 10_000_000;

struct MfGuard;

impl MfGuard {
    fn new() -> Result<Self, RendererError> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED)
                .ok()
                .map_err(|e| RendererError::Mp4Export(format!("COM init failed: {e}")))?;
            if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
                CoUninitialize();
                return Err(RendererError::Mp4Export(format!(
                    "Media Foundation startup failed: {e}"
                )));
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

pub struct MediaFoundationSink {
    writer: IMFSinkWriter,
    video_stream: u32,
    audio: Option<(u32, Pcm16Audio, usize)>,
    width: u32,
    height: u32,
    fps: u32,
    frame: u64,
    nv12_scratch: Vec<u8>,
    _guard: MfGuard,
}

impl MediaFoundationSink {
    pub fn new(
        out: &Path,
        width: u32,
        height: u32,
        fps: u32,
        bitrate: u32,
        audio: Option<Pcm16Audio>,
    ) -> Result<Self, RendererError> {
        let guard = MfGuard::new()?;
        let mf_err = |ctx: &str, e: windows::core::Error| {
            RendererError::Mp4Export(format!("{ctx}: {e}"))
        };

        unsafe {
            let mut attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attrs, 2).map_err(|e| mf_err("MFCreateAttributes", e))?;
            let attrs = attrs.ok_or_else(|| {
                RendererError::Mp4Export("MFCreateAttributes returned None".to_string())
            })?;
            attrs
                .SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)
                .map_err(|e| mf_err("enable hardware transforms", e))?;
            attrs
                .SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)
                .map_err(|e| mf_err("set MPEG4 container", e))?;

            let writer = MFCreateSinkWriterFromURL(&HSTRING::from(out.as_os_str()), None, &attrs)
                .map_err(|e| mf_err("MFCreateSinkWriterFromURL", e))?;

            // 映像ストリーム: H.264 High Profile
            let vout = video_type(MFVideoFormat_H264, width, height, fps)
                .map_err(|e| mf_err("create H.264 output media type", e))?;
            vout.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)
                .map_err(|e| mf_err("set video bitrate", e))?;
            vout.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)
                .map_err(|e| mf_err("set H.264 profile", e))?;
            let video_stream = writer
                .AddStream(&vout)
                .map_err(|e| mf_err("AddStream(H.264)", e))?;

            let vin = video_type(MFVideoFormat_NV12, width, height, fps)
                .map_err(|e| mf_err("create NV12 input media type", e))?;
            vin.SetUINT32(&MF_MT_DEFAULT_STRIDE, width)
                .map_err(|e| mf_err("set NV12 stride", e))?;
            vin.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)
                .map_err(|e| mf_err("set NV12 independent samples", e))?;
            writer
                .SetInputMediaType(video_stream, &vin, None)
                .map_err(|e| mf_err("SetInputMediaType(NV12)", e))?;

            // 任意の音声ストリーム (AAC 192kbps)
            let audio_state = if let Some(pcm) = audio {
                let aout = MFCreateMediaType()
                    .map_err(|e| mf_err("create AAC output media type", e))?;
                aout.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
                    .map_err(|e| mf_err("set audio major type", e))?;
                aout.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)
                    .map_err(|e| mf_err("set AAC subtype", e))?;
                aout.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)
                    .map_err(|e| mf_err("set AAC bps", e))?;
                aout.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, pcm.sample_rate)
                    .map_err(|e| mf_err("set AAC rate", e))?;
                aout.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, u32::from(pcm.channels))
                    .map_err(|e| mf_err("set AAC channels", e))?;
                aout.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 24_000)
                    .map_err(|e| mf_err("set AAC bitrate", e))?;
                let audio_stream = writer
                    .AddStream(&aout)
                    .map_err(|e| mf_err("AddStream(AAC)", e))?;

                let ain = MFCreateMediaType()
                    .map_err(|e| mf_err("create PCM input media type", e))?;
                ain.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
                    .map_err(|e| mf_err("set PCM major type", e))?;
                ain.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)
                    .map_err(|e| mf_err("set PCM subtype", e))?;
                ain.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)
                    .map_err(|e| mf_err("set PCM bps", e))?;
                ain.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, pcm.sample_rate)
                    .map_err(|e| mf_err("set PCM rate", e))?;
                ain.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, u32::from(pcm.channels))
                    .map_err(|e| mf_err("set PCM channels", e))?;
                ain.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, u32::from(pcm.channels) * 2)
                    .map_err(|e| mf_err("set PCM block align", e))?;
                ain.SetUINT32(
                    &MF_MT_AUDIO_AVG_BYTES_PER_SECOND,
                    pcm.sample_rate * u32::from(pcm.channels) * 2,
                )
                .map_err(|e| mf_err("set PCM avg bytes", e))?;
                writer
                    .SetInputMediaType(audio_stream, &ain, None)
                    .map_err(|e| mf_err("SetInputMediaType(PCM)", e))?;

                Some((audio_stream, pcm, 0usize))
            } else {
                None
            };

            writer
                .BeginWriting()
                .map_err(|e| mf_err("BeginWriting", e))?;

            Ok(Self {
                writer,
                video_stream,
                audio: audio_state,
                width,
                height,
                fps,
                frame: 0,
                nv12_scratch: Vec::new(),
                _guard: guard,
            })
        }
    }

    fn write_audio_until(&mut self, until_hns: i64) -> Result<(), RendererError> {
        let Some((stream, ref pcm, ref mut pos)) = self.audio else {
            return Ok(());
        };
        let ch = usize::from(pcm.channels).max(1);
        let total = pcm.samples.len() / ch;
        let end = ((until_hns as i128 * i128::from(pcm.sample_rate) / i128::from(HNS)) as usize)
            .min(total);
        while *pos < end {
            let n = (end - *pos).min(pcm.sample_rate as usize);
            let slice = &pcm.samples[*pos * ch..(*pos + n) * ch];
            let bytes: &[u8] = bytemuck::cast_slice(slice);
            let t = (*pos as i64) * HNS / i64::from(pcm.sample_rate);
            let dur = (n as i64) * HNS / i64::from(pcm.sample_rate);
            unsafe {
                write_sample(&self.writer, stream, bytes, t, dur)
                    .map_err(|e| RendererError::Mp4Export(format!("write audio sample: {e}")))?;
            }
            *pos += n;
        }
        Ok(())
    }
}

impl VideoSink for MediaFoundationSink {
    fn write_rgba_frame(&mut self, rgba: &[u8]) -> Result<(), RendererError> {
        rgba8_to_nv12_bt709(
            rgba,
            self.width as usize,
            self.height as usize,
            &mut self.nv12_scratch,
        );
        let fps = i64::from(self.fps.max(1));
        let t = (self.frame as i64) * HNS / fps;
        let next = ((self.frame + 1) as i64) * HNS / fps;
        unsafe {
            write_sample(&self.writer, self.video_stream, &self.nv12_scratch, t, next - t)
                .map_err(|e| RendererError::Mp4Export(format!("write video sample: {e}")))?;
        }
        self.frame += 1;
        self.write_audio_until(next)
    }

    fn finish(mut self: Box<Self>) -> Result<(), RendererError> {
        let fps = i64::from(self.fps.max(1));
        let video_end = (self.frame as i64) * HNS / fps;
        self.write_audio_until(video_end)?;
        unsafe {
            self.writer
                .Finalize()
                .map_err(|e| RendererError::Mp4Export(format!("Finalize MP4: {e}")))?;
        }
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
        t.SetUINT64(&MF_MT_FRAME_SIZE, ((u64::from(w)) << 32) | u64::from(h))?;
        t.SetUINT64(&MF_MT_FRAME_RATE, ((u64::from(fps)) << 32) | 1)?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)?;
        t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        Ok(t)
    }
}

unsafe fn write_sample(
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
