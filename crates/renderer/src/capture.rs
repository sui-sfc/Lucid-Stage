//! オフスクリーンレンダラー（PNG 連番 & MP4 書き出し共通）。
//!
//! リアルタイムプレビューと同一の `StageRenderer` と `EvaluatedCamera` を使用し、
//! sRGB 基準 (`Rgba8UnormSrgb`) で 1920×1080 等の任意解像度 RGBA8 / PNG を出力する。

use std::fs;
use std::path::{Path, PathBuf};

use camera_engine::EvaluatedCamera;
use image::{ImageBuffer, Rgba};
use tracing::info;

use crate::RendererError;
use crate::city_renderer::{StageFrame, StageRenderer};
use crate::theme::{SceneMode, StageRenderOptions};

/// オフスクリーン出力用の標準カラーフォーマット（sRGB 基準）。
pub const OFFSCREEN_COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// PNG 連番ファイル名を生成する（例: `frame_000000.png`）。
pub fn frame_png_path(output_dir: &Path, frame_number: u64) -> PathBuf {
    output_dir.join(format!("frame_{frame_number:06}.png"))
}

/// オフスクリーン描画＋PNG/RGBA8 読み戻し器。
pub struct OffscreenPngRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    adapter_info: wgpu::AdapterInfo,
    stage: StageRenderer,
    color_tex: wgpu::Texture,
    color_view: wgpu::TextureView,
    readback_buf: wgpu::Buffer,
    padded_bytes_per_row: u32,
    width: u32,
    height: u32,
}

impl OffscreenPngRenderer {
    /// ヘッドレス GPU（またはフォールバックアダプタ）を初期化してオフスクリーンレンダラーを作成する。
    pub async fn new_headless(width: u32, height: u32) -> Result<Self, RendererError> {
        let instance = wgpu::Instance::default();
        let adapter = match instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
                ..Default::default()
            })
            .await
        {
            Ok(a) => a,
            Err(_) => instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::LowPower,
                    compatible_surface: None,
                    force_fallback_adapter: true,
                    ..Default::default()
                })
                .await
                .map_err(|e| {
                    RendererError::GpuInit(format!("no compatible GPU adapter found: {e}"))
                })?,
        };

        let adapter_info = adapter.get_info();
        info!(
            adapter = %adapter_info.name,
            backend = ?adapter_info.backend,
            device_type = ?adapter_info.device_type,
            width,
            height,
            "Initialized headless wgpu renderer"
        );

        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("lucid_stage_headless_device"),
                ..Default::default()
            })
            .await
            .map_err(|e| RendererError::GpuInit(format!("failed to create wgpu device: {e}")))?;

        Ok(Self::from_device(
            device,
            queue,
            adapter_info,
            width,
            height,
        ))
    }

    pub fn from_device(
        device: wgpu::Device,
        queue: wgpu::Queue,
        adapter_info: wgpu::AdapterInfo,
        width: u32,
        height: u32,
    ) -> Self {
        let w = width.max(1);
        let h = height.max(1);
        let stage = StageRenderer::new(&device, &queue, OFFSCREEN_COLOR_FORMAT, w, h);

        let color_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("offscreen_stage_color"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: OFFSCREEN_COLOR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let color_view = color_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let unpadded = w * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bytes_per_row = unpadded.div_ceil(align) * align;
        let readback_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("offscreen_stage_readback"),
            size: u64::from(padded_bytes_per_row) * u64::from(h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        Self {
            device,
            queue,
            adapter_info,
            stage,
            color_tex,
            color_view,
            readback_buf,
            padded_bytes_per_row,
            width: w,
            height: h,
        }
    }

    pub fn adapter_info(&self) -> &wgpu::AdapterInfo {
        &self.adapter_info
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// PMX モデルの設定・姿勢の更新用。
    pub fn stage_mut(&mut self) -> &mut StageRenderer {
        &mut self.stage
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// `StageFrame` と `StageRenderOptions` に従って 1 フレーム描画し、sRGB RGBA8 ピクセル列を返す。
    pub fn render_stage_rgba8(
        &mut self,
        camera: &EvaluatedCamera,
        frame: &StageFrame<'_>,
        options: StageRenderOptions,
    ) -> Result<Vec<u8>, RendererError> {
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("offscreen_stage_encoder"),
            });

        self.stage.render_frame(
            &self.device,
            &self.queue,
            &mut encoder,
            &self.color_view,
            camera,
            frame,
            options,
        );

        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.color_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &self.readback_buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.padded_bytes_per_row),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );

        let submission = self.queue.submit(Some(encoder.finish()));

        let slice = self.readback_buf.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = self.device.poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: None,
        });
        rx.recv()
            .map_err(|e| RendererError::Readback(format!("map channel error: {e}")))?
            .map_err(|e| RendererError::Readback(format!("buffer map failed: {e}")))?;

        let mapped = slice
            .get_mapped_range()
            .map_err(|e| RendererError::Readback(format!("get_mapped_range failed: {e}")))?;
        let unpadded = (self.width * 4) as usize;
        let padded = self.padded_bytes_per_row as usize;
        let mut pixels = Vec::with_capacity(unpadded * (self.height as usize));
        for row in 0..(self.height as usize) {
            let start = row * padded;
            pixels.extend_from_slice(&mapped[start..start + unpadded]);
        }
        drop(mapped);
        self.readback_buf.unmap();

        Ok(pixels)
    }

    /// P0 互換: デバッグ検証シーンを 1 フレーム描画して PNG 保存する。
    pub fn render_to_png(
        &mut self,
        camera: &EvaluatedCamera,
        output_path: &Path,
    ) -> Result<(), RendererError> {
        let frame = StageFrame {
            city: None,
            time: (camera.raw_mmd.vmd_frame / 30.0) as f32,
            intensity: 0.0,
            beat: 0.0,
            is_final: false,
            accent: [1.0; 3],
            lyric: None,
            vanish: 0.0,
        };
        let opts = StageRenderOptions {
            scene_mode: SceneMode::DebugVerification,
            ..Default::default()
        };
        self.render_stage_to_png(camera, &frame, opts, output_path)
    }

    /// `StageFrame` と `StageRenderOptions` で 1 フレーム描画し PNG 保存する。
    pub fn render_stage_to_png(
        &mut self,
        camera: &EvaluatedCamera,
        frame: &StageFrame<'_>,
        options: StageRenderOptions,
        output_path: &Path,
    ) -> Result<(), RendererError> {
        if let Some(parent) = output_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|source| RendererError::PngSave {
                path: output_path.to_path_buf(),
                reason: format!("failed to create output directory: {source}"),
            })?;
        }

        let pixels = self.render_stage_rgba8(camera, frame, options)?;
        let img: ImageBuffer<Rgba<u8>, Vec<u8>> =
            ImageBuffer::from_raw(self.width, self.height, pixels).ok_or_else(|| {
                RendererError::PngSave {
                    path: output_path.to_path_buf(),
                    reason: "invalid RGBA buffer dimensions".to_string(),
                }
            })?;

        img.save(output_path).map_err(|e| RendererError::PngSave {
            path: output_path.to_path_buf(),
            reason: e.to_string(),
        })?;

        Ok(())
    }
}
