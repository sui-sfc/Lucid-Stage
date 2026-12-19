//! 曲の終わりにモデルが光の粒になって消える演出（粒の描画）。
//!
//! 粒の位置は「消え始めてからの秒数」だけで決まる（シークしても同じ絵になる）。
//! 粒の出どころはモデルの頂点の一部で、足元から上へ走る消失ラインが通った所から舞い上がる。

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use wgpu::util::DeviceExt;

use crate::city_renderer::STAGE_DEPTH_FORMAT;

/// 消失ラインが足元から頭まで上がる秒数。
pub const VANISH_SWEEP_SECS: f32 = 3.2;
/// 粒が舞い上がって消えるまでの秒数。
const LIFE_SECS: f32 = 3.0;
pub const MAX_SPARKLES: usize = 1536;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SparkleUniform {
    view_proj: [[f32; 4]; 4],
    right: [f32; 4],
    up: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Sparkle {
    pos_size: [f32; 4],
    color: [f32; 4],
}

pub struct SparkleRenderer {
    uniform_buf: wgpu::Buffer,
    instance_buf: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    pipeline: wgpu::RenderPipeline,
    count: u32,
    scratch: Vec<Sparkle>,
}

fn hash(i: u32, salt: u32) -> f32 {
    let mut x = i.wrapping_mul(0x9E37_79B9) ^ salt.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 16;
    x = x.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^= x >> 16;
    (x & 0x00FF_FFFF) as f32 / 16_777_216.0
}

impl SparkleRenderer {
    pub fn new(device: &wgpu::Device, color_format: wgpu::TextureFormat) -> Self {
        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sparkle_uniform"),
            size: std::mem::size_of::<SparkleUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let instance_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("sparkle_instances"),
            contents: bytemuck::cast_slice(&vec![Sparkle::zeroed(); MAX_SPARKLES]),
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sparkle_bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sparkle_bg"),
            layout: &bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buf.as_entire_binding(),
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sparkle_layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/sparkle.wgsl"));
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sparkle_pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_sparkle"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Sparkle>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4],
                })],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: STAGE_DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_sparkle"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: color_format,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::SrcAlpha,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent::OVER,
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        Self {
            uniform_buf,
            instance_buf,
            bind_group,
            pipeline,
            count: 0,
            scratch: Vec::with_capacity(MAX_SPARKLES),
        }
    }

    /// `vanish` 秒（消え始めてから）の粒を用意する。`base` はモデル表面の点（Lucid 右手系）、
    /// `y_range` はモデルの高さの範囲。粒が無ければ `false`。
    pub fn prepare(
        &mut self,
        queue: &wgpu::Queue,
        view_proj: Mat4,
        view: Mat4,
        base: &[Vec3],
        y_range: (f32, f32),
        vanish: f32,
        accent: [f32; 3],
    ) -> bool {
        self.count = 0;
        if vanish <= 0.0 || base.is_empty() {
            return false;
        }
        let (y0, y1) = y_range;
        let span = (y1 - y0).max(1.0);
        self.scratch.clear();
        for (i, &p) in base.iter().enumerate().take(MAX_SPARKLES) {
            let i = i as u32;
            let h = ((p.y - y0) / span).clamp(0.0, 1.0);
            // 消失ラインがこの高さを通った時刻（少しばらつかせる）
            let release = (h + (hash(i, 1) - 0.5) * 0.08) * VANISH_SWEEP_SECS;
            let age = vanish - release;
            if !(0.0..LIFE_SECS).contains(&age) {
                continue;
            }
            let k = age / LIFE_SECS;
            let speed = 5.0 + 9.0 * hash(i, 2);
            let swirl_r = 0.6 + 2.4 * hash(i, 3) * k;
            let a = hash(i, 4) * std::f32::consts::TAU + age * (1.5 + hash(i, 5));
            let pos = p + Vec3::new(
                a.cos() * swirl_r,
                speed * age + 1.5 * age * age,
                a.sin() * swirl_r,
            );
            let size = 0.25 + 0.45 * hash(i, 6);
            let w = hash(i, 7);
            let col = [
                accent[0] * (1.0 - w) + w,
                accent[1] * (1.0 - w) + w,
                accent[2] * (1.0 - w) + w,
            ];
            // 生まれた瞬間に強く光り、だんだん薄れる
            let alpha =
                (1.0 - k).powf(1.5) * (0.6 + 0.4 * (age * 12.0 + hash(i, 8) * 6.0).sin().abs());
            self.scratch.push(Sparkle {
                pos_size: [pos.x, pos.y, pos.z, size],
                color: [col[0], col[1], col[2], alpha],
            });
        }
        if self.scratch.is_empty() {
            return false;
        }
        let inv = view.inverse();
        let u = SparkleUniform {
            view_proj: view_proj.to_cols_array_2d(),
            right: inv
                .x_axis
                .truncate()
                .normalize_or_zero()
                .extend(0.0)
                .to_array(),
            up: inv
                .y_axis
                .truncate()
                .normalize_or_zero()
                .extend(0.0)
                .to_array(),
        };
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&u));
        queue.write_buffer(&self.instance_buf, 0, bytemuck::cast_slice(&self.scratch));
        self.count = self.scratch.len() as u32;
        true
    }

    pub fn draw<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        if self.count == 0 {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, self.instance_buf.slice(..));
        pass.draw(0..6, 0..self.count);
    }
}
