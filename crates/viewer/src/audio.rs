//! プレビュー用の音声再生（cpal）。再生位置をそのまま映像の時計に使う。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};

struct Shared {
    samples: Vec<f32>,
    channels: usize,
    /// 再生位置（入力のフレーム、f64 のビット列）
    pos: AtomicU64,
    playing: AtomicBool,
}

pub struct AudioOut {
    shared: Arc<Shared>,
    rate: u32,
    _stream: cpal::Stream,
}

impl AudioOut {
    pub fn new(samples: Vec<f32>, channels: usize, rate: u32) -> Result<Self, String> {
        let shared = Arc::new(Shared {
            samples,
            channels: channels.max(1),
            pos: AtomicU64::new(0f64.to_bits()),
            playing: AtomicBool::new(false),
        });
        let device = cpal::default_host()
            .default_output_device()
            .ok_or("音声出力デバイスがありません")?;
        let supported = device.default_output_config().map_err(|e| e.to_string())?;
        let format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();
        use cpal::SampleFormat as F;
        let s = shared.clone();
        let stream = match format {
            F::F32 => build::<f32>(&device, config, s, rate),
            F::I16 => build::<i16>(&device, config, s, rate),
            F::U16 => build::<u16>(&device, config, s, rate),
            F::I32 => build::<i32>(&device, config, s, rate),
            f => Err(format!("未対応のサンプル形式: {f}")),
        }?;
        stream.play().map_err(|e| e.to_string())?;
        Ok(Self {
            shared,
            rate,
            _stream: stream,
        })
    }

    pub fn seconds(&self) -> f64 {
        f64::from_bits(self.shared.pos.load(Ordering::Relaxed)) / self.rate as f64
    }

    pub fn seek(&self, t: f64) {
        self.shared
            .pos
            .store((t.max(0.0) * self.rate as f64).to_bits(), Ordering::Relaxed);
    }

    pub fn set_playing(&self, on: bool) {
        self.shared.playing.store(on, Ordering::Relaxed);
    }
}

fn build<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    s: Arc<Shared>,
    src_rate: u32,
) -> Result<cpal::Stream, String> {
    let out_ch = config.channels as usize;
    let ratio = src_rate as f64 / config.sample_rate as f64;
    let frames = s.samples.len() / s.channels;
    device
        .build_output_stream(
            config,
            move |out: &mut [T], _: &cpal::OutputCallbackInfo| {
                let mut pos = f64::from_bits(s.pos.load(Ordering::Relaxed));
                let playing = s.playing.load(Ordering::Relaxed);
                for frame in out.chunks_mut(out_ch) {
                    if !playing || pos + 1.0 >= frames as f64 {
                        frame.iter_mut().for_each(|v| *v = T::from_sample(0.0));
                        continue;
                    }
                    let i = pos as usize;
                    let f = (pos - i as f64) as f32;
                    for (c, v) in frame.iter_mut().enumerate() {
                        let sc = if s.channels == 1 {
                            0
                        } else {
                            c.min(s.channels - 1)
                        };
                        let a = s.samples[i * s.channels + sc];
                        let b = s.samples[(i + 1) * s.channels + sc];
                        *v = T::from_sample(a + (b - a) * f);
                    }
                    pos += ratio;
                }
                s.pos.store(pos.to_bits(), Ordering::Relaxed);
            },
            |e| eprintln!("音声出力エラー: {e}"),
            None,
        )
        .map_err(|e| e.to_string())
}
