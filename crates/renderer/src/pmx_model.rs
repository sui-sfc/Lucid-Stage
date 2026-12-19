//! PMX モデルの GPU 資源（頂点・材質・テクスチャ・ボーン行列）と描画。
//!
//! `StageRenderer`（SCAN CITY）の深度テスト付きオーバーレイパスで、シルエットの代わりに描く。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use bytemuck::{Pod, Zeroable};
use camera_engine::EvaluatedCamera;
use glam::{Mat4, Vec3};
use model_engine::PmxModel;
use model_engine::pmx::{SphereMode, Toon, material_flags};
use tracing::warn;
use wgpu::util::DeviceExt;

use crate::city_renderer::STAGE_DEPTH_FORMAT;

/// 光の来る方向（Lucid 右手系）。MMD の既定照明 (-0.5, -1, 0.5) の逆向きを z 反転したもの。
pub const LIGHT_DIR: Vec3 = Vec3::new(0.5, 1.0, 0.5);

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    view_proj: [[f32; 4]; 4],
    camera_pos: [f32; 4],
    light_dir: [f32; 4],
    accent_color: [f32; 4],
    model_params: [f32; 4],
    screen: [f32; 4],
}

/// 1 フレーム分のモデルの姿勢（`model_engine::Animator::evaluate` の結果）。
pub struct ModelPose<'a> {
    pub skin: &'a [Mat4],
    pub positions: &'a [Vec3],
    pub positions_changed: bool,
}

/// モデルの見た目の調整値。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModelLook {
    pub brightness: f32,
    /// 背景のネオンに馴染ませる縁の光の強さ
    pub rim: f32,
    /// 床に落ちる影の濃さ
    pub shadow: f32,
}

impl Default for ModelLook {
    fn default() -> Self {
        Self {
            brightness: 1.0,
            rim: 0.25,
            shadow: 0.45,
        }
    }
}

fn depth_state(write: bool, compare: wgpu::CompareFunction) -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: STAGE_DEPTH_FORMAT,
        depth_write_enabled: Some(write),
        depth_compare: Some(compare),
        stencil: Default::default(),
        bias: Default::default(),
    }
}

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
    edge: wgpu::RenderPipeline,
    shadow: wgpu::RenderPipeline,
}

pub struct ModelGpu {
    globals_buf: wgpu::Buffer,
    bone_buf: wgpu::Buffer,
    globals_bg: wgpu::BindGroup,
    srgb_out: bool,
    pos_buf: wgpu::Buffer,
    static_buf: wgpu::Buffer,
    index_buf: wgpu::Buffer,
    materials: Vec<GpuMaterial>,
    pipelines: Pipelines,
    bones: usize,
    /// 光の粒の出どころにする頂点（番号・ボーン・重み・初期位置）
    sparkle_src: Vec<SparkleSource>,
    /// モデルの高さの範囲（初期姿勢, MMD 単位）
    y_range: (f32, f32),
    /// 読めなかったテクスチャ（警告表示用）
    pub missing_textures: Vec<String>,
}

struct SparkleSource {
    index: usize,
    joints: [u32; 4],
    weights: [f32; 4],
    rest: Vec3,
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
        color_format: wgpu::TextureFormat,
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

        let storage = wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let uniform = wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let globals_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("model_globals_bgl"),
            entries: &[bgl_entry(0, uniform), bgl_entry(1, storage)],
        });
        let globals_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("model_globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bone_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("model_bones"),
            contents: bytemuck::cast_slice(&vec![
                Mat4::IDENTITY.to_cols_array_2d();
                model.bones.len().max(1)
            ]),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });
        let globals_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("model_globals_bg"),
            layout: &globals_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: globals_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: bone_buf.as_entire_binding(),
                },
            ],
        });

        let n = model.vertices.len().max(1);
        let stride = n.div_ceil(crate::sparkle::MAX_SPARKLES).max(1);
        let sparkle_src = statics
            .iter()
            .enumerate()
            .step_by(stride)
            .map(|(index, sv)| SparkleSource {
                index,
                joints: sv.joints,
                weights: sv.weights,
                rest: model.vertices[index].position,
            })
            .collect();
        let y_range = model
            .vertices
            .iter()
            .fold((f32::MAX, f32::MIN), |(a, b), v| {
                (a.min(v.position.y), b.max(v.position.y))
            });
        Self {
            pipelines: Pipelines::new(device, &globals_bgl, &mat_bgl, color_format),
            globals_buf,
            bone_buf,
            globals_bg,
            srgb_out: color_format.is_srgb(),
            pos_buf,
            static_buf,
            index_buf,
            materials,
            bones: model.bones.len(),
            sparkle_src,
            y_range: if y_range.0 <= y_range.1 {
                y_range
            } else {
                (0.0, 20.0)
            },
            missing_textures: missing,
        }
    }

    pub fn bone_count(&self) -> usize {
        self.bones.max(1)
    }

    /// 姿勢（ボーン行列とモーフ後の頂点位置）を GPU へ送る。
    pub(crate) fn upload_pose(&self, queue: &wgpu::Queue, pose: &ModelPose<'_>) {
        let n = self.bone_count().min(pose.skin.len());
        let mats: Vec<[[f32; 4]; 4]> = pose.skin[..n].iter().map(Mat4::to_cols_array_2d).collect();
        queue.write_buffer(&self.bone_buf, 0, bytemuck::cast_slice(&mats));
        if pose.positions_changed {
            queue.write_buffer(&self.pos_buf, 0, bytemuck::cast_slice(pose.positions));
        }
    }

    /// モデルの高さの範囲（MMD 単位）。
    pub(crate) fn y_range(&self) -> (f32, f32) {
        self.y_range
    }

    /// 粒の出どころの点を今の姿勢でスキニングして返す（Lucid 右手系）。
    pub(crate) fn sparkle_points(&self, pose: &ModelPose<'_>, out: &mut Vec<Vec3>) {
        out.clear();
        for s in &self.sparkle_src {
            let p = pose.positions.get(s.index).copied().unwrap_or(s.rest);
            let mut q = Vec3::ZERO;
            for (j, w) in s.joints.iter().zip(s.weights) {
                if w > 0.0
                    && let Some(m) = pose.skin.get(*j as usize)
                {
                    q += m.transform_point3(p) * w;
                }
            }
            out.push(Vec3::new(q.x, q.y, -q.z));
        }
    }

    /// カメラと見た目を GPU へ送る。描画パスを始める前に呼ぶ。
    /// `cut_y` より下は消える（曲の終わりの演出。使わないときは `f32::MIN`）。
    pub(crate) fn upload_frame(
        &self,
        queue: &wgpu::Queue,
        camera: &EvaluatedCamera,
        look: ModelLook,
        accent: [f32; 3],
        intensity: f32,
        size: (u32, u32),
        cut_y: f32,
    ) {
        let globals = Globals {
            view_proj: camera.view_proj.to_cols_array_2d(),
            camera_pos: camera.state.camera_position.extend(1.0).to_array(),
            light_dir: LIGHT_DIR.normalize().extend(0.0).to_array(),
            accent_color: [accent[0], accent[1], accent[2], 1.0],
            model_params: [look.brightness, look.rim, look.shadow, intensity],
            screen: [
                size.0 as f32,
                size.1 as f32,
                if self.srgb_out { 1.0 } else { 0.0 },
                cut_y.max(-1e6),
            ],
        };
        queue.write_buffer(&self.globals_buf, 0, bytemuck::bytes_of(&globals));
    }

    /// 床への影 → 本体 → 輪郭線の順に描く。影の重なりはステンシルで 1 回だけ塗る。
    pub(crate) fn draw_overlay<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        pass.set_bind_group(0, &self.globals_bg, &[]);
        self.draw_shadow(pass);
        self.draw(pass);
    }

    fn bind<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        pass.set_vertex_buffer(0, self.pos_buf.slice(..));
        pass.set_vertex_buffer(1, self.static_buf.slice(..));
        pass.set_index_buffer(self.index_buf.slice(..), wgpu::IndexFormat::Uint32);
    }

    /// 材質順に描き（MMD と同じ半透明の重なり）、最後に輪郭線を描く。
    fn draw<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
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

    fn draw_shadow<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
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
        color_format: wgpu::TextureFormat,
    ) -> Self {
        let module = device.create_shader_module(wgpu::include_wgsl!("shaders/pmx_model.wgsl"));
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
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: color_format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        // PMX の面は z 反転後に時計回りが表になる
        let cw = wgpu::FrontFace::Cw;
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
            edge: make("vs_edge", "fs_edge", Some(wgpu::Face::Front), cw, less),
            shadow: make("vs_shadow", "fs_shadow", None, cw, shadow_depth),
        }
    }
}
