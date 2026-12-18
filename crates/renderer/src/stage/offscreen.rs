//! 画面なしで Stage を描き、RGBA（PNG 用）または NV12（動画エンコーダー用）で読み出す。

use bytemuck::{Pod, Zeroable};
use tracing::info;

use super::{CityLayout, StageFrame, StageRenderer};
use crate::RendererError;

/// 書き出しの色形式（sRGB で描き、NV12 変換は sRGB の値をそのまま読む）。
pub const STAGE_OUT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Dims {
    w: u32,
    h: u32,
}

/// NV12 のバイト数（Y 面 + UV 面）。
pub fn nv12_len(w: u32, h: u32) -> usize {
    (w * h + w * h / 2) as usize
}

pub struct StageOffscreen {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub adapter_info: wgpu::AdapterInfo,
    pub renderer: StageRenderer,
    color: wgpu::Texture,
    color_view: wgpu::TextureView,
    nv12_pipeline: wgpu::ComputePipeline,
    nv12_bg: wgpu::BindGroup,
    nv12_buf: wgpu::Buffer,
    rgba_read: wgpu::Buffer,
    nv12_read: wgpu::Buffer,
    padded_row: u32,
    width: u32,
    height: u32,
}

impl StageOffscreen {
    /// 幅は 4 の倍数、高さは 2 の倍数（NV12 の都合）。
    pub async fn new_headless(
        width: u32,
        height: u32,
        layout: &CityLayout,
    ) -> Result<Self, RendererError> {
        let (w, h) = ((width.max(4) / 4) * 4, (height.max(2) / 2) * 2);
        let instance = wgpu::Instance::default();
        let mut adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
                ..Default::default()
            })
            .await;
        if adapter.is_err() {
            adapter = instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    force_fallback_adapter: true,
                    ..Default::default()
                })
                .await;
        }
        let adapter = adapter
            .map_err(|e| RendererError::GpuInit(format!("no compatible GPU adapter found: {e}")))?;
        let adapter_info = adapter.get_info();
        info!(adapter = %adapter_info.name, backend = ?adapter_info.backend, w, h, "Initialized headless stage renderer");
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("lucid_stage_export"),
                ..Default::default()
            })
            .await
            .map_err(|e| RendererError::GpuInit(format!("failed to create wgpu device: {e}")))?;

        let renderer = StageRenderer::new(&device, STAGE_OUT_FORMAT, w, h, layout);
        let color = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("stage_out"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: STAGE_OUT_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[wgpu::TextureFormat::Rgba8Unorm],
        });
        let color_view = color.create_view(&Default::default());
        let raw_view = color.create_view(&wgpu::TextureViewDescriptor {
            format: Some(wgpu::TextureFormat::Rgba8Unorm),
            ..Default::default()
        });

        let module = device.create_shader_module(wgpu::include_wgsl!("../shaders/stage/nv12.wgsl"));
        let nv12_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("nv12"),
            layout: None,
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let len = nv12_len(w, h) as u64;
        let nv12_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("nv12"),
            size: len,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let dims = wgpu::util::DeviceExt::create_buffer_init(
            &device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("nv12_dims"),
                contents: bytemuck::bytes_of(&Dims { w, h }),
                usage: wgpu::BufferUsages::UNIFORM,
            },
        );
        let nv12_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("nv12_bg"),
            layout: &nv12_pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&raw_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: nv12_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: dims.as_entire_binding(),
                },
            ],
        });
        let nv12_read = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("nv12_read"),
            size: len,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let padded_row = (w * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
            * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let rgba_read = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rgba_read"),
            size: u64::from(padded_row) * u64::from(h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        Ok(Self {
            device,
            queue,
            adapter_info,
            renderer,
            color,
            color_view,
            nv12_pipeline,
            nv12_bg,
            nv12_buf,
            rgba_read,
            nv12_read,
            padded_row,
            width: w,
            height: h,
        })
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn draw(&mut self, frame: &StageFrame, encoder: &mut wgpu::CommandEncoder) {
        self.renderer
            .render(&self.device, &self.queue, encoder, &self.color_view, frame);
    }

    fn read(
        &self,
        buf: &wgpu::Buffer,
        submission: wgpu::SubmissionIndex,
    ) -> Result<Vec<u8>, RendererError> {
        let slice = buf.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = self.device.poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: None,
        });
        rx.recv()
            .map_err(|e| RendererError::Readback(e.to_string()))?
            .map_err(|e| RendererError::Readback(e.to_string()))?;
        let data = slice
            .get_mapped_range()
            .map_err(|e| RendererError::Readback(e.to_string()))?
            .to_vec();
        buf.unmap();
        Ok(data)
    }

    /// 描いて sRGB の RGBA8（`w * h * 4` バイト）を返す。
    pub fn render_rgba(&mut self, frame: &StageFrame) -> Result<Vec<u8>, RendererError> {
        let mut encoder = self.device.create_command_encoder(&Default::default());
        self.draw(frame, &mut encoder);
        encoder.copy_texture_to_buffer(
            self.color.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &self.rgba_read,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.padded_row),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );
        let sub = self.queue.submit(Some(encoder.finish()));
        let data = self.read(&self.rgba_read, sub)?;
        let row = (self.width * 4) as usize;
        let mut out = Vec::with_capacity(row * self.height as usize);
        for y in 0..self.height as usize {
            let s = y * self.padded_row as usize;
            out.extend_from_slice(&data[s..s + row]);
        }
        Ok(out)
    }

    /// 描いて NV12（BT.709・リミテッドレンジ）を返す。
    pub fn render_nv12(&mut self, frame: &StageFrame) -> Result<Vec<u8>, RendererError> {
        let mut encoder = self.device.create_command_encoder(&Default::default());
        self.draw(frame, &mut encoder);
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.nv12_pipeline);
            pass.set_bind_group(0, &self.nv12_bg, &[]);
            pass.dispatch_workgroups(
                (self.width / 4).div_ceil(8),
                (self.height / 2).div_ceil(8),
                1,
            );
        }
        encoder.copy_buffer_to_buffer(
            &self.nv12_buf,
            0,
            &self.nv12_read,
            0,
            nv12_len(self.width, self.height) as u64,
        );
        let sub = self.queue.submit(Some(encoder.finish()));
        self.read(&self.nv12_read, sub)
    }
}
