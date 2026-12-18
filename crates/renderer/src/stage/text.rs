//! 歌詞の文字: CPU で 1 行ずつ画像にし（ab_glyph）、ビル側面の板として描く。

use std::collections::HashMap;
use std::path::Path;

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use wgpu::util::DeviceExt;

use super::{HDR_FORMAT, PREMUL_BLEND, depth_state, msaa, shader};

/// 横書きで長い行は、真ん中に近い空白で 2 段に分ける（ビルの面に収まりやすくする）。
pub fn split_rows(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= 7 {
        return text.to_string();
    }
    let mid = chars.len() as f32 / 2.0;
    let best = chars
        .iter()
        .enumerate()
        .filter(|(_, c)| **c == ' ' || **c == '　')
        .min_by(|a, b| {
            (a.0 as f32 - mid)
                .abs()
                .total_cmp(&(b.0 as f32 - mid).abs())
        });
    match best {
        Some((i, _)) if (i as f32 - mid).abs() < mid * 0.6 => {
            let (a, b): (String, String) =
                (chars[..i].iter().collect(), chars[i + 1..].iter().collect());
            format!("{}\n{}", a.trim(), b.trim())
        }
        _ => text.to_string(),
    }
}

/// 1 行の文字画像（R8: 文字の濃さ）。
pub struct GlyphImage {
    pub width: u32,
    pub height: u32,
    pub alpha: Vec<u8>,
}

pub struct GlyphRaster {
    font: FontVec,
    px: f32,
}

impl GlyphRaster {
    /// TTF / OTF / TTC（先頭のフォント）を読む。
    pub fn from_file(path: &Path, px: f32) -> Option<Self> {
        let data = std::fs::read(path).ok()?;
        let font = FontVec::try_from_vec_and_index(data, 0).ok()?;
        Some(Self { font, px })
    }

    /// OS の日本語フォントを探す（同梱はしない）。
    pub fn system_default(px: f32) -> Option<Self> {
        const CANDIDATES: &[&str] = &[
            "C:/Windows/Fonts/YuGothB.ttc",
            "C:/Windows/Fonts/meiryob.ttc",
            "C:/Windows/Fonts/meiryo.ttc",
            "C:/Windows/Fonts/msgothic.ttc",
            "/System/Library/Fonts/ヒラギノ角ゴシック W6.ttc",
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Bold.ttc",
        ];
        CANDIDATES
            .iter()
            .find_map(|p| Self::from_file(Path::new(p), px))
    }

    /// 横書き（`vertical = false`）または縦書きで 1 行を描く。
    pub fn rasterize(&self, text: &str, vertical: bool) -> GlyphImage {
        let font = self.font.as_scaled(PxScale::from(self.px));
        let pad = (self.px * 0.25) as i32;
        let cell = self.px * 1.1;
        let chars: Vec<char> = if vertical {
            text.chars()
                .map(|c| if c == '\n' { ' ' } else { c })
                .filter(|c| !c.is_control())
                .collect()
        } else {
            text.chars()
                .filter(|c| *c == '\n' || !c.is_control())
                .collect()
        };
        // 配置: (文字, 左上の x, ベースラインの y)
        let mut placed = Vec::with_capacity(chars.len());
        let (w, h) = if vertical {
            let mut y = 0.0;
            for &c in &chars {
                let adv = font.h_advance(font.glyph_id(c));
                placed.push((c, (cell - adv) * 0.5, y + font.ascent()));
                y += if c == ' ' || c == '　' {
                    cell * 0.5
                } else {
                    cell
                };
            }
            (cell, y.max(cell))
        } else {
            // 段ごとに中央揃え
            let line_h = (font.ascent() - font.descent()) * 1.1;
            let rows: Vec<&[char]> = chars.split(|c| *c == '\n').collect();
            let widths: Vec<f32> = rows
                .iter()
                .map(|r| r.iter().map(|&c| font.h_advance(font.glyph_id(c))).sum())
                .collect();
            let max_w = widths.iter().copied().fold(1.0f32, f32::max);
            for (ri, row) in rows.iter().enumerate() {
                let mut x = (max_w - widths[ri]) * 0.5;
                let mut prev = None;
                for &c in row.iter() {
                    let id = font.glyph_id(c);
                    if let Some(p) = prev {
                        x += font.kern(p, id);
                    }
                    placed.push((c, x, font.ascent() + ri as f32 * line_h));
                    x += font.h_advance(id);
                    prev = Some(id);
                }
            }
            (max_w, line_h * rows.len() as f32)
        };
        let width = (w.ceil() as i32 + pad * 2).max(1) as u32;
        let height = (h.ceil() as i32 + pad * 2).max(1) as u32;
        let mut alpha = vec![0u8; (width * height) as usize];
        for (c, x, y) in placed {
            let mut glyph = font.scaled_glyph(c);
            glyph.position = ab_glyph::point(x + pad as f32, y + pad as f32);
            if let Some(outline) = self.font.outline_glyph(glyph) {
                let b = outline.px_bounds();
                outline.draw(|gx, gy, cov| {
                    let px = b.min.x as i32 + gx as i32;
                    let py = b.min.y as i32 + gy as i32;
                    if px >= 0 && py >= 0 && (px as u32) < width && (py as u32) < height {
                        let i = (py as u32 * width + px as u32) as usize;
                        alpha[i] = alpha[i].max((cov * 255.0) as u8);
                    }
                });
            }
        }
        GlyphImage {
            width,
            height,
            alpha,
        }
    }
}

/// 描く歌詞の板 1 枚。
#[derive(Debug, Clone, PartialEq)]
pub struct LyricQuad {
    /// 行の識別子（同じ行は同じ画像を使い回す）
    pub key: u64,
    pub text: String,
    pub vertical: bool,
    /// 左上・右上・右下・左下（ワールド座標）
    pub corners: [Vec3; 4],
    pub opacity: f32,
    pub glow: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LyricVertex {
    pos: [f32; 3],
    uv: [f32; 2],
    style: [f32; 2],
}

struct Cached {
    bind_group: wgpu::BindGroup,
    aspect: f32,
    last_used: u64,
}

pub(crate) struct LyricGpu {
    pipeline: wgpu::RenderPipeline,
    bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    raster: Option<GlyphRaster>,
    cache: HashMap<u64, Cached>,
    draws: Vec<(u64, wgpu::Buffer)>,
    tick: u64,
}

impl LyricGpu {
    pub(crate) fn new(device: &wgpu::Device, globals: &wgpu::BindGroupLayout) -> Self {
        let module = shader(
            device,
            "lyric.wgsl",
            include_str!("../shaders/stage/lyric.wgsl"),
        );
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("lyric_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("lyric_layout"),
            bind_group_layouts: &[Some(globals), Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("lyric"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_lyric"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<LyricVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Float32x2],
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(depth_state(false, wgpu::CompareFunction::LessEqual)),
            multisample: msaa(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_lyric"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format: HDR_FORMAT, blend: Some(PREMUL_BLEND), write_mask: wgpu::ColorWrites::ALL })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        Self {
            pipeline,
            bgl,
            sampler,
            raster: None,
            cache: HashMap::new(),
            draws: Vec::new(),
            tick: 0,
        }
    }

    pub(crate) fn set_font(&mut self, raster: Option<GlyphRaster>) {
        self.raster = raster;
        self.cache.clear();
    }

    pub(crate) fn has_font(&self) -> bool {
        self.raster.is_some()
    }

    fn upload(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        img: &GlyphImage,
    ) -> wgpu::BindGroup {
        // 縮小表示でちらつかないようミップを作る
        let levels = 32 - img.width.max(img.height).leading_zeros();
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("lyric_glyphs"),
            size: wgpu::Extent3d {
                width: img.width,
                height: img.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let mut cur = image::GrayImage::from_raw(img.width, img.height, img.alpha.clone())
            .expect("glyph image size");
        for level in 0..levels {
            let (w, h) = cur.dimensions();
            let row = w.div_ceil(256) * 256;
            let mut padded = vec![0u8; (row * h) as usize];
            for y in 0..h {
                let s = (y * w) as usize;
                padded[(y * row) as usize..(y * row + w) as usize]
                    .copy_from_slice(&cur.as_raw()[s..s + w as usize]);
            }
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &tex,
                    mip_level: level,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &padded,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(h),
                },
                wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
            );
            if level + 1 < levels {
                cur = image::imageops::resize(
                    &cur,
                    (w / 2).max(1),
                    (h / 2).max(1),
                    image::imageops::FilterType::Triangle,
                );
            }
        }
        let view = tex.create_view(&Default::default());
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("lyric_bg"),
            layout: &self.bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }

    /// 文字画像の縦横比（横 / 縦）。配置の計算に使う。
    pub(crate) fn aspect(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        key: u64,
        text: &str,
        vertical: bool,
    ) -> Option<f32> {
        self.tick += 1;
        if let Some(c) = self.cache.get_mut(&key) {
            c.last_used = self.tick;
            return Some(c.aspect);
        }
        let img = self.raster.as_ref()?.rasterize(text, vertical);
        let bind_group = self.upload(device, queue, &img);
        let aspect = img.width as f32 / img.height as f32;
        self.cache.insert(
            key,
            Cached {
                bind_group,
                aspect,
                last_used: self.tick,
            },
        );
        if self.cache.len() > 8 {
            let oldest = self
                .cache
                .iter()
                .min_by_key(|(_, c)| c.last_used)
                .map(|(k, _)| *k);
            if let Some(k) = oldest {
                self.cache.remove(&k);
            }
        }
        Some(aspect)
    }

    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        quads: &[LyricQuad],
    ) {
        self.draws.clear();
        for q in quads {
            if self
                .aspect(device, queue, q.key, &q.text, q.vertical)
                .is_none()
            {
                continue;
            }
            let uv = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
            let v = |i: usize| LyricVertex {
                pos: q.corners[i].to_array(),
                uv: uv[i],
                style: [q.opacity, q.glow],
            };
            let verts = [v(0), v(1), v(2), v(0), v(2), v(3)];
            let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("lyric_quad"),
                contents: bytemuck::cast_slice(&verts),
                usage: wgpu::BufferUsages::VERTEX,
            });
            self.draws.push((q.key, buf));
        }
    }

    pub(crate) fn draw<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        if self.draws.is_empty() {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        for (key, buf) in &self.draws {
            if let Some(c) = self.cache.get(key) {
                pass.set_bind_group(1, &c.bind_group, &[]);
                pass.set_vertex_buffer(0, buf.slice(..));
                pass.draw(0..6, 0..1);
            }
        }
    }
}
