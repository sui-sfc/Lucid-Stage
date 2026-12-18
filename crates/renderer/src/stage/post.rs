//! ブルーム（1/4 解像度の明部をぼかして足す）と出力形式への合成。

use bytemuck::{Pod, Zeroable};

use super::HDR_FORMAT;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PostUniform {
    p: [f32; 4],
    dir: [f32; 4],
}

struct Views {
    a: wgpu::TextureView,
    b: wgpu::TextureView,
    w: u32,
    h: u32,
}

pub(crate) struct Post {
    bright: wgpu::RenderPipeline,
    blur: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// 0: 明部抽出 1: 横ぼかし 2: 縦ぼかし 3: 合成
    uniforms: [wgpu::Buffer; 4],
    views: Views,
}

fn small(device: &wgpu::Device, w: u32, h: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("bloom"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

impl Views {
    fn new(device: &wgpu::Device, w: u32, h: u32) -> Self {
        let (w, h) = ((w / 4).max(1), (h / 4).max(1));
        Self {
            a: small(device, w, h),
            b: small(device, w, h),
            w,
            h,
        }
    }
}

impl Post {
    pub(crate) fn new(
        device: &wgpu::Device,
        out_format: wgpu::TextureFormat,
        w: u32,
        h: u32,
    ) -> Self {
        let src = include_str!("../shaders/stage/post.wgsl");
        let out_srgb = out_format.is_srgb();
        // 表示空間で計算しているので、sRGB 出力のときは最後にリニアへ戻す（書き込み時に再び sRGB になる）
        let encode = if out_srgb {
            "fn encode_out(c: vec3<f32>) -> vec3<f32> { return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045)); }"
        } else {
            "fn encode_out(c: vec3<f32>) -> vec3<f32> { return c; }"
        };
        let src = format!("{encode}\n{src}");
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("post.wgsl"),
            source: wgpu::ShaderSource::Wgsl(src.into()),
        });
        let tex_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("post_bgl"),
            entries: &[
                tex_entry(0),
                tex_entry(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("post_layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipe = |fs: &str, format: wgpu::TextureFormat| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(fs),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_full"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let uniform = || {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("post_uniform"),
                size: std::mem::size_of::<PostUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        Self {
            bright: pipe("fs_bright", HDR_FORMAT),
            blur: pipe("fs_blur", HDR_FORMAT),
            composite: pipe("fs_composite", out_format),
            bgl,
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            uniforms: [uniform(), uniform(), uniform(), uniform()],
            views: Views::new(device, w, h),
        }
    }

    pub(crate) fn resize(&mut self, device: &wgpu::Device, w: u32, h: u32) {
        self.views = Views::new(device, w, h);
    }

    #[allow(clippy::too_many_arguments)]
    fn pass(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &wgpu::RenderPipeline,
        src: &wgpu::TextureView,
        extra: &wgpu::TextureView,
        uniform: &wgpu::Buffer,
        dst: &wgpu::TextureView,
    ) {
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("post_bg"),
            layout: &self.bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(src),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(extra),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: uniform.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("post"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: dst,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &bg, &[]);
        pass.draw(0..3, 0..1);
    }

    pub(crate) fn run(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        src: &wgpu::TextureView,
        out: &wgpu::TextureView,
        bloom: f32,
    ) {
        let v = &self.views;
        let (fw, fh) = (v.w as f32 * 4.0, v.h as f32 * 4.0);
        let (sw, sh) = (v.w as f32, v.h as f32);
        let u = [
            PostUniform {
                p: [bloom, 0.62, 1.0 / fw, 1.0 / fh],
                dir: [0.0; 4],
            },
            PostUniform {
                p: [bloom, 0.0, 0.0, 0.0],
                dir: [1.0 / sw, 0.0, 0.0, 0.0],
            },
            PostUniform {
                p: [bloom, 0.0, 0.0, 0.0],
                dir: [0.0, 1.0 / sh, 0.0, 0.0],
            },
            PostUniform {
                p: [bloom, 0.0, 0.0, 0.0],
                dir: [0.0; 4],
            },
        ];
        for (buf, val) in self.uniforms.iter().zip(&u) {
            queue.write_buffer(buf, 0, bytemuck::bytes_of(val));
        }
        self.pass(
            device,
            encoder,
            &self.bright,
            src,
            src,
            &self.uniforms[0],
            &v.a,
        );
        self.pass(
            device,
            encoder,
            &self.blur,
            &v.a,
            &v.a,
            &self.uniforms[1],
            &v.b,
        );
        self.pass(
            device,
            encoder,
            &self.blur,
            &v.b,
            &v.b,
            &self.uniforms[2],
            &v.a,
        );
        self.pass(
            device,
            encoder,
            &self.composite,
            src,
            &v.a,
            &self.uniforms[3],
            out,
        );
    }
}
