//! PMX モデルの GPU 資源（頂点・材質・テクスチャ）と描画。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use model_engine::PmxModel;
use model_engine::pmx::{SphereMode, Toon, material_flags};
use tracing::warn;
use wgpu::util::DeviceExt;

use super::{ALPHA_BLEND, HDR_FORMAT, depth_state, msaa, shader};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct StaticVertex {
    normal: [f32; 3],
    uv: [f32; 2],
    joints: [u32; 4],
    weights: [f32; 4],
    edge: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct MaterialUniform {
    diffuse: [f32; 4],
    ambient: [f32; 4],
    specular: [f32; 4],
    edge_color: [f32; 4],
    misc: [f32; 4],
}

struct GpuMaterial {
    bind_group: wgpu::BindGroup,
    start: u32,
    count: u32,
    double_sided: bool,
    edge: bool,
    shadow: bool,
    visible: bool,
}

struct Pipelines {
    main_cull: wgpu::RenderPipeline,
    main_both: wgpu::RenderPipeline,
    mirror_cull: wgpu::RenderPipeline,
    mirror_both: wgpu::RenderPipeline,
    edge: wgpu::RenderPipeline,
    shadow: wgpu::RenderPipeline,
}

pub struct ModelGpu {
    pos_buf: wgpu::Buffer,
    static_buf: wgpu::Buffer,
    index_buf: wgpu::Buffer,
    materials: Vec<GpuMaterial>,
    pipelines: Pipelines,
    bones: usize,
    /// 読めなかったテクスチャ（警告表示用）
    pub missing_textures: Vec<String>,
}

/// テクスチャのパスを、大文字小文字の違いも許して探す（Windows で作られたモデルを他 OS で読むため）。
fn resolve_path(dir: &Path, rel: &str) -> Option<PathBuf> {
    let direct = dir.join(rel);
    if direct.exists() {
        return Some(direct);
    }
    let mut cur = dir.to_path_buf();
    for part in rel.split('/').filter(|p| !p.is_empty()) {
        let lower = part.to_lowercase();
        let found = std::fs::read_dir(&cur)
            .ok()?
            .flatten()
            .find(|e| e.file_name().to_string_lossy().to_lowercase() == lower)?;
        cur = found.path();
    }
    Some(cur)
}

fn upload_rgba(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    img: image::RgbaImage,
    mips: bool,
) -> wgpu::TextureView {
    let (w, h) = img.dimensions();
    let levels = if mips {
        32 - w.max(h).max(1).leading_zeros()
    } else {
        1
    };
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("model_texture"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: levels,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        // MMD と同じく表示空間の値のまま扱う（sRGB デコードしない）
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let mut level_img = img;
    for level in 0..levels {
        let (lw, lh) = level_img.dimensions();
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: level,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &level_img,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(lw * 4),
                rows_per_image: Some(lh),
            },
            wgpu::Extent3d {
                width: lw,
                height: lh,
                depth_or_array_layers: 1,
            },
        );
        if level + 1 < levels {
            level_img = image::imageops::resize(
                &level_img,
                (lw / 2).max(1),
                (lh / 2).max(1),
                image::imageops::FilterType::Triangle,
            );
        }
    }
    tex.create_view(&Default::default())
}

/// 共有トゥーン（toon01..10）の代わりの手続き的なランプ。上が明るく、下ほど影色になる。
fn shared_toon(index: u8) -> image::RgbaImage {
    let shade = [0.80, 0.86, 0.80, 0.83, 0.86, 0.80, 0.90, 0.78, 0.84, 0.88][index as usize % 10];
    image::RgbaImage::from_fn(1, 32, |_, y| {
        let t = y as f32 / 31.0;
        let k = 1.0 - (1.0 - shade) * smooth(0.40, 0.55, t);
        let v = (k * 255.0) as u8;
        image::Rgba([v, v, (k.powf(0.9) * 255.0) as u8, 255])
    })
}

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl ModelGpu {
    /// `dir` はモデルファイルのあるフォルダ（テクスチャの相対パスの基準）。
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        globals_bgl: &wgpu::BindGroupLayout,
        model: &PmxModel,
        dir: &Path,
    ) -> Self {
        let positions: Vec<[f32; 3]> = model
            .vertices
            .iter()
            .map(|v| v.position.to_array())
            .collect();
        let statics: Vec<StaticVertex> = model
            .vertices
            .iter()
            .map(|v| {
                let (joints, weights) = v.weight.as_bdef4();
                let joints = joints.map(|j| j.min(model.bones.len().saturating_sub(1) as u32));
                StaticVertex {
                    normal: v.normal.normalize_or_zero().to_array(),
                    uv: v.uv,
                    joints,
                    weights,
                    edge: v.edge_scale,
                }
            })
            .collect();
        let pos_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("model_positions"),
            contents: bytemuck::cast_slice(&positions),
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        });
        let static_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("model_static"),
            contents: bytemuck::cast_slice(&statics),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let index_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("model_indices"),
            contents: bytemuck::cast_slice(&model.indices),
            usage: wgpu::BufferUsages::INDEX,
        });

        let mat_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("model_material_bgl"),
            entries: &[
                bgl_entry(
                    0,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
                bgl_tex(1),
                bgl_tex(2),
                bgl_tex(3),
                bgl_entry(
                    4,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
                bgl_entry(
                    5,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
            ],
        });
        let samp = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 8,
            ..Default::default()
        });
        let clamp_samp = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let white = upload_rgba(
            device,
            queue,
            image::RgbaImage::from_pixel(1, 1, image::Rgba([255; 4])),
            false,
        );
        let mut cache: HashMap<i32, Option<wgpu::TextureView>> = HashMap::new();
        let mut missing = Vec::new();
        let mut load = |idx: i32, mips: bool| -> Option<wgpu::TextureView> {
            if idx < 0 || idx as usize >= model.textures.len() {
                return None;
            }
            cache
                .entry(idx)
                .or_insert_with(|| {
                    let rel = &model.textures[idx as usize];
                    let img = resolve_path(dir, rel).and_then(|p| image::open(&p).ok());
                    match img {
                        Some(img) => Some(upload_rgba(device, queue, img.to_rgba8(), mips)),
                        None => {
                            warn!(texture = %rel, "テクスチャを読めません（白で代用）");
                            missing.push(rel.clone());
                            None
                        }
                    }
                })
                .clone()
        };
        let mut toon_cache: HashMap<u8, wgpu::TextureView> = HashMap::new();

        let mut materials = Vec::with_capacity(model.materials.len());
        let mut start = 0u32;
        for m in &model.materials {
            let texture = load(m.texture, true);
            let sphere = if m.sphere_mode == SphereMode::None {
                None
            } else {
                load(m.sphere, false)
            };
            let toon = match m.toon {
                Toon::Texture(i) => load(i, false),
                Toon::Shared(k) => Some(
                    toon_cache
                        .entry(k)
                        .or_insert_with(|| upload_rgba(device, queue, shared_toon(k), false))
                        .clone(),
                ),
            };
            let sphere_mode = match (m.sphere_mode, sphere.is_some()) {
                (SphereMode::Multiply, true) => 1.0,
                (SphereMode::Add, true) => 2.0,
                _ => 0.0,
            };
            let u = MaterialUniform {
                diffuse: m.diffuse.to_array(),
                ambient: [m.ambient.x, m.ambient.y, m.ambient.z, sphere_mode],
                specular: [m.specular.x, m.specular.y, m.specular.z, m.specular_power],
                edge_color: m.edge_color.to_array(),
                misc: [
                    m.edge_size,
                    texture.is_some() as u32 as f32,
                    toon.is_some() as u32 as f32,
                    0.0,
                ],
            };
            let ubuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("model_material"),
                contents: bytemuck::bytes_of(&u),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let t = texture.as_ref().unwrap_or(&white);
            let s = sphere.as_ref().unwrap_or(&white);
            let tn = toon.as_ref().unwrap_or(&white);
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("model_material_bg"),
                layout: &mat_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: ubuf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(t),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(s),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(tn),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::Sampler(&samp),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: wgpu::BindingResource::Sampler(&clamp_samp),
                    },
                ],
            });
            materials.push(GpuMaterial {
                bind_group,
                start,
                count: m.index_count,
                double_sided: m.has(material_flags::DOUBLE_SIDED),
                edge: m.has(material_flags::EDGE) && m.edge_size > 0.0 && m.edge_color.w > 0.0,
                shadow: m.has(material_flags::GROUND_SHADOW),
                visible: m.diffuse.w > 0.001,
            });
            start += m.index_count;
        }

        Self {
            pipelines: Pipelines::new(device, globals_bgl, &mat_bgl),
            pos_buf,
            static_buf,
            index_buf,
            materials,
            bones: model.bones.len(),
            missing_textures: missing,
        }
    }

    pub fn bone_count(&self) -> usize {
        self.bones.max(1)
    }

    pub(crate) fn update_positions(&self, queue: &wgpu::Queue, positions: &[Vec3], changed: bool) {
        if changed {
            queue.write_buffer(&self.pos_buf, 0, bytemuck::cast_slice(positions));
        }
    }

    fn bind<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        pass.set_vertex_buffer(0, self.pos_buf.slice(..));
        pass.set_vertex_buffer(1, self.static_buf.slice(..));
        pass.set_index_buffer(self.index_buf.slice(..), wgpu::IndexFormat::Uint32);
    }

    /// 材質順に描き（MMD と同じ半透明の重なり）、最後に輪郭線を描く。
    pub(crate) fn draw<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        self.bind(pass);
        for m in self.materials.iter().filter(|m| m.visible && m.count > 0) {
            pass.set_pipeline(if m.double_sided {
                &self.pipelines.main_both
            } else {
                &self.pipelines.main_cull
            });
            pass.set_bind_group(1, &m.bind_group, &[]);
            pass.draw_indexed(m.start..m.start + m.count, 0, 0..1);
        }
        pass.set_pipeline(&self.pipelines.edge);
        for m in self
            .materials
            .iter()
            .filter(|m| m.visible && m.edge && m.count > 0)
        {
            pass.set_bind_group(1, &m.bind_group, &[]);
            pass.draw_indexed(m.start..m.start + m.count, 0, 0..1);
        }
    }

    pub(crate) fn draw_mirror<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        self.bind(pass);
        for m in self.materials.iter().filter(|m| m.visible && m.count > 0) {
            pass.set_pipeline(if m.double_sided {
                &self.pipelines.mirror_both
            } else {
                &self.pipelines.mirror_cull
            });
            pass.set_bind_group(1, &m.bind_group, &[]);
            pass.draw_indexed(m.start..m.start + m.count, 0, 0..1);
        }
    }

    pub(crate) fn draw_shadow<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        self.bind(pass);
        pass.set_pipeline(&self.pipelines.shadow);
        pass.set_stencil_reference(0);
        for m in self
            .materials
            .iter()
            .filter(|m| m.visible && m.shadow && m.count > 0)
        {
            pass.set_bind_group(1, &m.bind_group, &[]);
            pass.draw_indexed(m.start..m.start + m.count, 0, 0..1);
        }
    }
}

fn bgl_entry(binding: u32, ty: wgpu::BindingType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
        ty,
        count: None,
    }
}

fn bgl_tex(binding: u32) -> wgpu::BindGroupLayoutEntry {
    bgl_entry(
        binding,
        wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
    )
}

impl Pipelines {
    fn new(
        device: &wgpu::Device,
        globals: &wgpu::BindGroupLayout,
        mat: &wgpu::BindGroupLayout,
    ) -> Self {
        let module = shader(
            device,
            "model.wgsl",
            include_str!("../shaders/stage/model.wgsl"),
        );
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("model_layout"),
            bind_group_layouts: &[Some(globals), Some(mat)],
            immediate_size: 0,
        });
        let buffers = [
            Some(wgpu::VertexBufferLayout {
                array_stride: 12,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3],
            }),
            Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<StaticVertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![1 => Float32x3, 2 => Float32x2, 3 => Uint32x4, 4 => Float32x4, 5 => Float32],
            }),
        ];
        let make = |vs: &str,
                    fs: &str,
                    cull: Option<wgpu::Face>,
                    front: wgpu::FrontFace,
                    depth: wgpu::DepthStencilState| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(vs),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers: &buffers,
                },
                primitive: wgpu::PrimitiveState {
                    cull_mode: cull,
                    front_face: front,
                    ..Default::default()
                },
                depth_stencil: Some(depth),
                multisample: msaa(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: HDR_FORMAT,
                        blend: Some(ALPHA_BLEND),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        // PMX の面は z 反転後に時計回りが表になる。鏡像はさらに y を反転するので逆になる
        let cw = wgpu::FrontFace::Cw;
        let ccw = wgpu::FrontFace::Ccw;
        let less = depth_state(true, wgpu::CompareFunction::LessEqual);
        let mut shadow_depth = depth_state(false, wgpu::CompareFunction::LessEqual);
        let face = wgpu::StencilFaceState {
            compare: wgpu::CompareFunction::Equal,
            fail_op: wgpu::StencilOperation::Keep,
            depth_fail_op: wgpu::StencilOperation::Keep,
            pass_op: wgpu::StencilOperation::IncrementClamp,
        };
        shadow_depth.stencil = wgpu::StencilState {
            front: face,
            back: face,
            read_mask: 0xff,
            write_mask: 0xff,
        };
        shadow_depth.bias = wgpu::DepthBiasState {
            constant: -2,
            slope_scale: -1.0,
            clamp: 0.0,
        };
        Self {
            main_cull: make(
                "vs_main",
                "fs_main",
                Some(wgpu::Face::Back),
                cw,
                less.clone(),
            ),
            main_both: make("vs_main", "fs_main", None, cw, less.clone()),
            mirror_cull: make(
                "vs_mirror",
                "fs_mirror",
                Some(wgpu::Face::Back),
                ccw,
                less.clone(),
            ),
            mirror_both: make("vs_mirror", "fs_mirror", None, ccw, less.clone()),
            edge: make("vs_edge", "fs_edge", Some(wgpu::Face::Front), cw, less),
            shadow: make("vs_shadow", "fs_shadow", None, cw, shadow_depth),
        }
    }
}
