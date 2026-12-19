//! 歌詞の字幕描画（仕様書 4 節）。
//!
//! `cosmic-text` で日本語・英語の歌詞を白固定でテクスチャへ描き、画面下中央に字幕として重ねる。
//! （以前はビル側面に貼っていた。読みやすさのため字幕に変更）

use bytemuck::{Pod, Zeroable};
use cosmic_text::{
    Align, Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache, Weight,
};
use glam::Vec3;

use crate::city_renderer::STAGE_DEPTH_FORMAT;

/// 字幕に出す歌詞 1 行。
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveLyric {
    pub line_index: usize,
    pub text: String,
    /// 行のフェードイン/アウト込みの不透明度 (`0.0..=1.0`)
    pub alpha: f32,
    /// 確からしさ (`0.0..=1.0`)。低い行は小さく・弱く表示する
    pub confidence: f32,
    /// 行内の進行度 (`0.0..=1.0`)
    pub progress: f32,
}

const TEX_W: u32 = 2048;
const TEX_H: u32 = 384;
/// 字幕の横幅の半分（NDC。1.0 で画面幅いっぱい）
const SUBTITLE_WIDTH: f32 = 0.44;
/// 字幕の下端の位置（画面の高さに対する割合）
const SUBTITLE_BOTTOM: f32 = 0.05;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct LyricVertex {
    position: [f32; 3],
    uv: [f32; 2],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct LyricUniform {
    view_proj: [[f32; 4]; 4],
    params: [f32; 4],
}

/// 3D ビル側面歌詞レンダラー。
pub struct LyricWallRenderer {
    pipeline: wgpu::RenderPipeline,
    uniform_buf: wgpu::Buffer,
    vertex_buf: wgpu::Buffer,
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    font_system: FontSystem,
    swash_cache: SwashCache,
    cached_line: Option<(usize, String)>,
}

impl LyricWallRenderer {
    pub fn new(device: &wgpu::Device, color_format: wgpu::TextureFormat) -> Self {
        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lyric_wall_uniform"),
            size: std::mem::size_of::<LyricUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let vertex_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lyric_wall_vb"),
            size: (std::mem::size_of::<LyricVertex>() * 6) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("lyric_wall_tex"),
            size: wgpu::Extent3d {
                width: TEX_W,
                height: TEX_H,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let tex_view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("lyric_wall_sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });

        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("lyric_wall_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("lyric_wall_bg"),
            layout: &bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&tex_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });

        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("lyric_wall_layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });

        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/lyric_wall.wgsl"));

        let vlayout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<LyricVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2],
        };

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("lyric_wall_pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_lyric"),
                compilation_options: Default::default(),
                buffers: &[Some(vlayout)],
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
                entry_point: Some("fs_lyric"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: color_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        Self {
            pipeline,
            uniform_buf,
            vertex_buf,
            texture,
            bind_group,
            font_system: FontSystem::new(),
            swash_cache: SwashCache::new(),
            cached_line: None,
        }
    }

    /// 歌詞が有効なフレームに対してテクスチャ・頂点・Uniform を更新し、描画すべきなら `true` を返す。
    pub fn prepare(
        &mut self,
        queue: &wgpu::Queue,
        lyric: &ActiveLyric,
        width: u32,
        height: u32,
    ) -> bool {
        if lyric.text.trim().is_empty() || lyric.alpha <= 0.01 {
            return false;
        }

        // 行が変わったときだけ CPU ラスタライズ＆GPU 転送を行う
        let needs_raster = self
            .cached_line
            .as_ref()
            .map(|(idx, txt)| *idx != lyric.line_index || txt != &lyric.text)
            .unwrap_or(true);
        if needs_raster {
            let rgba = self.rasterize_lyric_rgba(&lyric.text);
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &rgba,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(TEX_W * 4),
                    rows_per_image: Some(TEX_H),
                },
                wgpu::Extent3d {
                    width: TEX_W,
                    height: TEX_H,
                    depth_or_array_layers: 1,
                },
            );
            self.cached_line = Some((lyric.line_index, lyric.text.clone()));
        }

        // 画面下中央の字幕（NDC で配置）。確からしさが低い行は小さく抑える（仕様書 4 節）
        let conf_scale = 0.75 + 0.25 * lyric.confidence.clamp(0.0, 1.0);
        let aspect = width.max(1) as f32 / height.max(1) as f32;
        let hw = SUBTITLE_WIDTH * conf_scale;
        let hh = hw * aspect * (TEX_H as f32 / TEX_W as f32);
        let cy = -1.0 + SUBTITLE_BOTTOM * 2.0 + hh;
        let z = 0.0;
        let tl = Vec3::new(-hw, cy + hh, z);
        let tr = Vec3::new(hw, cy + hh, z);
        let br = Vec3::new(hw, cy - hh, z);
        let bl = Vec3::new(-hw, cy - hh, z);

        let verts = [
            LyricVertex {
                position: tl.to_array(),
                uv: [0.0, 0.0],
            },
            LyricVertex {
                position: tr.to_array(),
                uv: [1.0, 0.0],
            },
            LyricVertex {
                position: br.to_array(),
                uv: [1.0, 1.0],
            },
            LyricVertex {
                position: tl.to_array(),
                uv: [0.0, 0.0],
            },
            LyricVertex {
                position: br.to_array(),
                uv: [1.0, 1.0],
            },
            LyricVertex {
                position: bl.to_array(),
                uv: [0.0, 1.0],
            },
        ];
        queue.write_buffer(&self.vertex_buf, 0, bytemuck::cast_slice(&verts));

        let uniform = LyricUniform {
            view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
            params: [lyric.alpha, lyric.confidence, lyric.progress, 0.0],
        };
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&uniform));
        true
    }

    pub fn draw<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, self.vertex_buf.slice(..));
        pass.draw(0..6, 0..1);
    }

    fn rasterize_lyric_rgba(&mut self, text: &str) -> Vec<u8> {
        let mut rgba = vec![0u8; (TEX_W * TEX_H * 4) as usize];

        // 長い行は 2 行まで折り返し、それでも収まらなければ文字を小さくする
        let attrs = Attrs::new().family(Family::SansSerif).weight(Weight::BOLD);
        let mut font_size = 150.0f32;
        let mut buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(font_size, font_size * 1.2),
        );
        buffer.set_size(&mut self.font_system, Some((TEX_W - 48) as f32), None);
        loop {
            buffer.set_metrics(
                &mut self.font_system,
                Metrics::new(font_size, font_size * 1.2),
            );
            buffer.set_text(&mut self.font_system, text, &attrs, Shaping::Advanced);
            buffer.shape_until_scroll(&mut self.font_system, false);
            let runs = buffer.layout_runs().count() as f32;
            if (runs <= 2.0 && runs * font_size * 1.2 <= (TEX_H - 16) as f32) || font_size <= 40.0 {
                break;
            }
            font_size *= 0.88;
        }
        let line_height = font_size * 1.2;

        for line in &mut buffer.lines {
            line.set_align(Some(Align::Center));
        }
        buffer.shape_until_scroll(&mut self.font_system, false);

        // 垂直方向センタリング
        let num_runs = buffer.layout_runs().count().max(1) as f32;
        let total_h = num_runs * line_height;
        let y_offset = (((TEX_H as f32) - total_h) * 0.5).max(8.0) as i32;
        let x_offset = 24i32;

        let white = Color::rgb(255, 255, 255);
        buffer.draw(
            &mut self.font_system,
            &mut self.swash_cache,
            white,
            |x, y, w, h, color| {
                let a = color.a();
                if a == 0 {
                    return;
                }
                let gx0 = x + x_offset;
                let gy0 = y + y_offset;
                for dy in 0..(h as i32) {
                    let py = gy0 + dy;
                    if py < 0 || py >= TEX_H as i32 {
                        continue;
                    }
                    for dx in 0..(w as i32) {
                        let px = gx0 + dx;
                        if px < 0 || px >= TEX_W as i32 {
                            continue;
                        }
                        let idx = ((py as u32 * TEX_W + px as u32) * 4) as usize;
                        rgba[idx] = 255;
                        rgba[idx + 1] = 255;
                        rgba[idx + 2] = 255;
                        rgba[idx + 3] = rgba[idx + 3].max(a);
                    }
                }
            },
        );

        rgba
    }
}
