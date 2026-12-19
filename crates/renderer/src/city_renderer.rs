//! 統合ステージレンダラー: SCAN CITY 3D HDR 都市背景＋2段階ブルーム＋ポストプロセス＋
//! ビル側面歌詞パネル＋人型シルエット＋P0 検証シーン。
//!
//! リアルタイムプレビュー、PNG 連番、MP4 書き出しのすべてがこの `StageRenderer` を共有する。

use bytemuck::{Pod, Zeroable};
use camera_engine::EvaluatedCamera;
use stage_score::StageCue;
use wgpu::util::DeviceExt;

use crate::city_geometry::{CityPoint, CitySeg, CityVertex, LyricFacade, ScanCityGeometry};
use crate::lyric_wall::LyricWallRenderer;
use crate::pmx_model::{ModelGpu, ModelLook, ModelPose};
use crate::scene::SceneRenderer;
use crate::silhouette::build_performer_silhouette;
use crate::theme::{SceneMode, StageRenderOptions};

pub const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// 都市・歌詞・シルエット・PMX モデルが共有する深度（ステンシルは PMX の床影の重なり防止用）。
pub const STAGE_DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth24PlusStencil8;
const TRAIN_BUF_CAPACITY: usize = 128;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct CityUniform {
    view_proj: [[f32; 4]; 4],
    cam_time: [f32; 4],
    stage_fx: [f32; 4],
    screen_cfg: [f32; 4],
    audio_bands: [f32; 4],
    scan_radii: [f32; 4],
    scan_strengths: [f32; 4],
    col_base: [f32; 4],
    col_accent: [f32; 4],
    col_sky_low: [f32; 4],
    col_sky_high: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct BloomParams {
    dir_thresh: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct StagePostUniform {
    params: [f32; 4],
    fx: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct SilhouetteUniform {
    view_proj: [[f32; 4]; 4],
    camera_pos: [f32; 4],
    rim_color: [f32; 4],
}

struct BloomStep {
    _params_buf: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

struct HdrTargets {
    hdr_view: wgpu::TextureView,
    tight_a_view: wgpu::TextureView,
    tight_b_view: wgpu::TextureView,
    wide_a_view: wgpu::TextureView,
    wide_b_view: wgpu::TextureView,
    tight_w: u32,
    tight_h: u32,
    wide_w: u32,
    wide_h: u32,
}

/// P1 SCAN CITY 都市背景（HDR + 2段階ブルーム + ポストプロセス）と P0 検証シーンを切り替えて描画する統合レンダラー。
pub struct StageRenderer {
    debug_scene: SceneRenderer,
    city_geom: ScanCityGeometry,

    city_face_pipeline: wgpu::RenderPipeline,
    city_line_pipeline: wgpu::RenderPipeline,
    city_point_pipeline: wgpu::RenderPipeline,
    city_uniform_buf: wgpu::Buffer,
    city_bg: wgpu::BindGroup,

    city_face_vb: wgpu::Buffer,
    city_face_count: u32,
    city_seg_vb: wgpu::Buffer,
    city_seg_count: u32,
    city_point_vb: wgpu::Buffer,
    city_point_count: u32,
    train_vb: wgpu::Buffer,
    train_staging: Vec<CitySeg>,

    bloom_bgl: wgpu::BindGroupLayout,
    bloom_bright_pipeline: wgpu::RenderPipeline,
    bloom_blur_pipeline: wgpu::RenderPipeline,
    bloom_sampler: wgpu::Sampler,
    // 6 ステップそれぞれ独立した Uniform バッファ＆バインドグループ（同一サブミッション内の上書き競合を防止）
    bloom_steps: [BloomStep; 6],

    post_bgl: wgpu::BindGroupLayout,
    post_pipeline: wgpu::RenderPipeline,
    post_uniform_buf: wgpu::Buffer,
    post_bg: wgpu::BindGroup,

    silhouette_pipeline: wgpu::RenderPipeline,
    silhouette_uniform_buf: wgpu::Buffer,
    silhouette_bg: wgpu::BindGroup,
    silhouette_vb: wgpu::Buffer,
    silhouette_count: u32,

    lyric_facades: Vec<LyricFacade>,
    lyric_wall: LyricWallRenderer,

    model: Option<ModelGpu>,
    model_posed: bool,
    /// PMX モデルの見た目（明るさ・縁の光・影）
    pub model_look: ModelLook,

    targets: HdrTargets,
    depth_view: wgpu::TextureView,
    width: u32,
    height: u32,
}

impl StageRenderer {
    pub fn new(
        device: &wgpu::Device,
        color_format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> Self {
        let w = width.max(1);
        let h = height.max(1);
        let debug_scene = SceneRenderer::new(device, color_format, w, h);

        // ── 1. SCAN CITY HDR ジオメトリ & パイプライン ──
        let city_geom = ScanCityGeometry::build(2026_1218);
        let city_uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("city_stage_uniform"),
            size: std::mem::size_of::<CityUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let city_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("city_stage_bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let city_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("city_stage_bg"),
            layout: &city_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: city_uniform_buf.as_entire_binding(),
            }],
        });
        let city_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("city_stage_layout"),
            bind_group_layouts: &[Some(&city_bgl)],
            immediate_size: 0,
        });
        let city_shader = device.create_shader_module(wgpu::include_wgsl!("shaders/city.wgsl"));

        let face_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<CityVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![
                0 => Float32x3,
                1 => Float32x3,
                2 => Float32x4
            ],
        };
        let seg_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<CitySeg>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![
                0 => Float32x4,
                1 => Float32x4,
                2 => Float32x4
            ],
        };
        let point_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<CityPoint>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![
                0 => Float32x4,
                1 => Float32x4
            ],
        };

        let additive = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };

        let city_face_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("city_face_pipeline"),
            layout: Some(&city_layout),
            vertex: wgpu::VertexState {
                module: &city_shader,
                entry_point: Some("vs_face"),
                compilation_options: Default::default(),
                buffers: &[Some(face_layout)],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: STAGE_DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &city_shader,
                entry_point: Some("fs_face"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: HDR_FORMAT,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let city_line_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("city_line_pipeline"),
            layout: Some(&city_layout),
            vertex: wgpu::VertexState {
                module: &city_shader,
                entry_point: Some("vs_line"),
                compilation_options: Default::default(),
                buffers: &[Some(seg_layout)],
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
                module: &city_shader,
                entry_point: Some("fs_line"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: HDR_FORMAT,
                    blend: Some(additive),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let city_point_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("city_point_pipeline"),
            layout: Some(&city_layout),
            vertex: wgpu::VertexState {
                module: &city_shader,
                entry_point: Some("vs_point"),
                compilation_options: Default::default(),
                buffers: &[Some(point_layout)],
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
                module: &city_shader,
                entry_point: Some("fs_point"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: HDR_FORMAT,
                    blend: Some(additive),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let city_face_vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("city_face_vb"),
            contents: bytemuck::cast_slice(&city_geom.face_vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let city_seg_vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("city_seg_vb"),
            contents: bytemuck::cast_slice(&city_geom.segs),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let city_point_vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("city_point_vb"),
            contents: bytemuck::cast_slice(&city_geom.points),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let train_vb = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("city_train_vb"),
            size: (std::mem::size_of::<CitySeg>() * TRAIN_BUF_CAPACITY) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // ── 2. 2段階ピラミッド HDR ブルーム ──
        let bloom_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("bloom_linear_sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });
        let bloom_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("bloom_bgl"),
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
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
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
        let bloom_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("bloom_layout"),
            bind_group_layouts: &[Some(&bloom_bgl)],
            immediate_size: 0,
        });
        let bloom_shader = device.create_shader_module(wgpu::include_wgsl!("shaders/bloom.wgsl"));

        let mk_bloom = |label: &str, fs_entry: &str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&bloom_layout),
                vertex: wgpu::VertexState {
                    module: &bloom_shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &bloom_shader,
                    entry_point: Some(fs_entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: HDR_FORMAT,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let bloom_bright_pipeline = mk_bloom("bloom_bright", "fs_bright");
        let bloom_blur_pipeline = mk_bloom("bloom_blur", "fs_blur");

        // ── 3. ポストプロセス合成 ──
        let post_uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("stage_post_uniform"),
            size: std::mem::size_of::<StagePostUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let post_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("stage_post_bgl"),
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
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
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
        let post_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("stage_post_layout"),
            bind_group_layouts: &[Some(&post_bgl)],
            immediate_size: 0,
        });
        let post_shader =
            device.create_shader_module(wgpu::include_wgsl!("shaders/stage_post.wgsl"));
        let post_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("stage_post_pipeline"),
            layout: Some(&post_layout),
            vertex: wgpu::VertexState {
                module: &post_shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &post_shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: color_format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        // ── 4. オーバーレイ用シルエット ──
        let silhouette_uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("silhouette_uniform"),
            size: std::mem::size_of::<SilhouetteUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sil_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("silhouette_bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let silhouette_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("silhouette_bg"),
            layout: &sil_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: silhouette_uniform_buf.as_entire_binding(),
            }],
        });
        let sil_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("silhouette_layout"),
            bind_group_layouts: &[Some(&sil_bgl)],
            immediate_size: 0,
        });
        let sil_shader =
            device.create_shader_module(wgpu::include_wgsl!("shaders/silhouette.wgsl"));
        let sil_vlayout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<CityVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![
                0 => Float32x3,
                1 => Float32x3,
                2 => Float32x4
            ],
        };
        let silhouette_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("silhouette_pipeline"),
            layout: Some(&sil_layout),
            vertex: wgpu::VertexState {
                module: &sil_shader,
                entry_point: Some("vs_sil"),
                compilation_options: Default::default(),
                buffers: &[Some(sil_vlayout)],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: STAGE_DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &sil_shader,
                entry_point: Some("fs_sil"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: color_format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let sil = build_performer_silhouette();
        let silhouette_vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("performer_silhouette_vb"),
            contents: bytemuck::cast_slice(&sil),
            usage: wgpu::BufferUsages::VERTEX,
        });

        let lyric_wall = LyricWallRenderer::new(device, color_format);
        let targets = create_hdr_targets(device, w, h);
        let bloom_steps =
            build_bloom_steps(device, &bloom_bgl, &bloom_sampler, &targets, w, h);
        let post_bg = build_post_bg(
            device,
            &post_bgl,
            &targets,
            &bloom_sampler,
            &post_uniform_buf,
        );
        let depth_view = create_depth_view(device, w, h);

        let lyric_facades = city_geom.lyric_facades.clone();
        let city_face_count = city_geom.face_vertices.len() as u32;
        let city_seg_count = city_geom.segs.len() as u32;
        let city_point_count = city_geom.points.len() as u32;

        Self {
            debug_scene,
            city_geom,
            city_face_pipeline,
            city_line_pipeline,
            city_point_pipeline,
            city_uniform_buf,
            city_bg,
            city_face_vb,
            city_face_count,
            city_seg_vb,
            city_seg_count,
            city_point_vb,
            city_point_count,
            train_vb,
            train_staging: Vec::with_capacity(TRAIN_BUF_CAPACITY),
            bloom_bgl,
            bloom_bright_pipeline,
            bloom_blur_pipeline,
            bloom_sampler,
            bloom_steps,
            post_bgl,
            post_pipeline,
            post_uniform_buf,
            post_bg,
            silhouette_pipeline,
            silhouette_uniform_buf,
            silhouette_bg,
            silhouette_vb,
            silhouette_count: sil.len() as u32,
            lyric_facades,
            lyric_wall,
            model: None,
            model_posed: false,
            model_look: ModelLook::default(),
            targets,
            depth_view,
            width: w,
            height: h,
        }
    }

    /// PMX モデルを設定する（`None` で外す）。モデルがある間はシルエットの代わりにモデルを描く。
    pub fn set_model(&mut self, model: Option<ModelGpu>) {
        self.model = model;
        self.model_posed = false;
    }

    pub fn has_model(&self) -> bool {
        self.model.is_some()
    }

    /// 次に描くフレームのモデルの姿勢を送る。`render_frame` の前に毎フレーム呼ぶ。
    pub fn set_model_pose(&mut self, queue: &wgpu::Queue, pose: &ModelPose<'_>) {
        if let Some(m) = &self.model {
            m.upload_pose(queue, pose);
            self.model_posed = true;
        }
    }

    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        self.debug_scene.resize(device, w, h);
        if w != self.width || h != self.height {
            self.width = w;
            self.height = h;
            self.targets = create_hdr_targets(device, w, h);
            self.bloom_steps = build_bloom_steps(
                device,
                &self.bloom_bgl,
                &self.bloom_sampler,
                &self.targets,
                w,
                h,
            );
            self.post_bg = build_post_bg(
                device,
                &self.post_bgl,
                &self.targets,
                &self.bloom_sampler,
                &self.post_uniform_buf,
            );
            self.depth_view = create_depth_view(device, w, h);
        }
    }

    /// 現在のカメラ・演出キュー・表示設定に従って 1 フレームを描画する。
    pub fn render_frame(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        camera: &EvaluatedCamera,
        cue: &StageCue,
        options: StageRenderOptions,
    ) {
        if options.scene_mode == SceneMode::DebugVerification {
            self.debug_scene
                .render_to_view(queue, encoder, color_view, camera);
            return;
        }

        let (base, accent, sky_low, sky_high) = options.theme.palette();
        let is_final = if cue.is_final_chorus { 1.0 } else { 0.0 };
        let uniform = CityUniform {
            view_proj: camera.view_proj.to_cols_array_2d(),
            cam_time: [
                camera.state.camera_position.x,
                camera.state.camera_position.y,
                camera.state.camera_position.z,
                cue.time as f32,
            ],
            stage_fx: [
                cue.intensity,
                cue.beat_pulse,
                cue.scan_radius,
                cue.window_density,
            ],
            screen_cfg: [
                self.width as f32,
                self.height as f32,
                options.max_luma.clamp(0.15, 1.0),
                is_final,
            ],
            audio_bands: [
                cue.downbeat_pulse,
                cue.bands[0],
                cue.bands[1],
                cue.bands[2],
            ],
            scan_radii: cue.scan_radii,
            scan_strengths: cue.scan_strengths,
            col_base: [base[0], base[1], base[2], 1.0],
            col_accent: [accent[0], accent[1], accent[2], 1.0],
            col_sky_low: [sky_low[0], sky_low[1], sky_low[2], 1.0],
            col_sky_high: [sky_high[0], sky_high[1], sky_high[2], 1.0],
        };
        queue.write_buffer(&self.city_uniform_buf, 0, bytemuck::bytes_of(&uniform));

        self.city_geom
            .train_segs_into(cue.time, &mut self.train_staging);
        let train_count = self.train_staging.len().min(TRAIN_BUF_CAPACITY);
        if train_count > 0 {
            queue.write_buffer(
                &self.train_vb,
                0,
                bytemuck::cast_slice(&self.train_staging[..train_count]),
            );
        }

        let post_uniform = StagePostUniform {
            params: [
                self.width as f32,
                self.height as f32,
                options.max_luma.clamp(0.15, 1.0),
                cue.time as f32,
            ],
            fx: [cue.intensity, cue.beat_pulse, is_final, 1.0],
        };
        queue.write_buffer(&self.post_uniform_buf, 0, bytemuck::bytes_of(&post_uniform));

        let draw_model = match &self.model {
            Some(m) if self.model_posed => {
                m.upload_frame(
                    queue,
                    camera,
                    self.model_look,
                    accent,
                    cue.intensity,
                    (self.width, self.height),
                );
                true
            }
            _ => false,
        };
        let draw_silhouette = options.silhouette_enabled && !draw_model;
        if draw_silhouette {
            let sil_u = SilhouetteUniform {
                view_proj: camera.view_proj.to_cols_array_2d(),
                camera_pos: camera.state.camera_position.extend(1.0).to_array(),
                rim_color: [base[0], base[1], base[2], 1.0],
            };
            queue.write_buffer(&self.silhouette_uniform_buf, 0, bytemuck::bytes_of(&sil_u));
        }

        let draw_lyric = if options.lyrics_enabled {
            cue.active_lyric.as_ref().is_some_and(|lyric| {
                self.lyric_wall.prepare(
                    queue,
                    &self.lyric_facades,
                    camera,
                    lyric,
                    self.width,
                    self.height,
                )
            })
        } else {
            false
        };

        // ── Pass 1: HDR シーンパス（黒塗り遮蔽面 + 発光ライン + 電車 + 粒子）──
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("scan_city_hdr_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.targets.hdr_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: f64::from(sky_high[0]),
                            g: f64::from(sky_high[1]),
                            b: f64::from(sky_high[2]),
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            pass.set_bind_group(0, &self.city_bg, &[]);

            pass.set_pipeline(&self.city_face_pipeline);
            pass.set_vertex_buffer(0, self.city_face_vb.slice(..));
            pass.draw(0..self.city_face_count, 0..1);

            pass.set_pipeline(&self.city_line_pipeline);
            pass.set_vertex_buffer(0, self.city_seg_vb.slice(..));
            pass.draw(0..6, 0..self.city_seg_count);

            if train_count > 0 {
                pass.set_vertex_buffer(0, self.train_vb.slice(..));
                pass.draw(0..6, 0..(train_count as u32));
            }

            pass.set_pipeline(&self.city_point_pipeline);
            pass.set_vertex_buffer(0, self.city_point_vb.slice(..));
            pass.draw(0..6, 0..self.city_point_count);
        }

        // ── Pass 2: 2段階ピラミッドブルーム (6 パス、各ステップ独立 Uniform) ──
        run_fs_pass(
            encoder,
            "bloom_bright_tight",
            &self.targets.tight_a_view,
            &self.bloom_bright_pipeline,
            &self.bloom_steps[0].bind_group,
        );
        run_fs_pass(
            encoder,
            "bloom_blur_tight_h",
            &self.targets.tight_b_view,
            &self.bloom_blur_pipeline,
            &self.bloom_steps[1].bind_group,
        );
        run_fs_pass(
            encoder,
            "bloom_blur_tight_v",
            &self.targets.tight_a_view,
            &self.bloom_blur_pipeline,
            &self.bloom_steps[2].bind_group,
        );
        run_fs_pass(
            encoder,
            "bloom_down_wide",
            &self.targets.wide_a_view,
            &self.bloom_bright_pipeline,
            &self.bloom_steps[3].bind_group,
        );
        run_fs_pass(
            encoder,
            "bloom_blur_wide_h",
            &self.targets.wide_b_view,
            &self.bloom_blur_pipeline,
            &self.bloom_steps[4].bind_group,
        );
        run_fs_pass(
            encoder,
            "bloom_blur_wide_v",
            &self.targets.wide_a_view,
            &self.bloom_blur_pipeline,
            &self.bloom_steps[5].bind_group,
        );

        // ── Pass 3: ポストプロセス合成 -> 最終ターゲット ──
        run_fs_pass(
            encoder,
            "stage_post_pass",
            color_view,
            &self.post_pipeline,
            &self.post_bg,
        );

        // ── Pass 4: 深度テスト付きオーバーレイ（PMX モデル or シルエット + ビル側面歌詞パネル）──
        if draw_model || draw_silhouette || draw_lyric {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("stage_overlay_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0),
                        store: wgpu::StoreOp::Discard,
                    }),
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            if let Some(m) = self.model.as_ref().filter(|_| draw_model) {
                m.draw_overlay(&mut pass);
            }

            if draw_silhouette {
                pass.set_pipeline(&self.silhouette_pipeline);
                pass.set_bind_group(0, &self.silhouette_bg, &[]);
                pass.set_vertex_buffer(0, self.silhouette_vb.slice(..));
                pass.draw(0..self.silhouette_count, 0..1);
            }

            if draw_lyric {
                self.lyric_wall.draw(&mut pass);
            }
        }
    }
}

fn run_fs_pass(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    target: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    bind_group: &wgpu::BindGroup,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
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
    pass.set_bind_group(0, bind_group, &[]);
    pass.draw(0..3, 0..1);
}

fn create_hdr_targets(device: &wgpu::Device, width: u32, height: u32) -> HdrTargets {
    let tight_w = (width / 2).max(1);
    let tight_h = (height / 2).max(1);
    let wide_w = (width / 4).max(1);
    let wide_h = (height / 4).max(1);

    let mk = |label: &str, w: u32, h: u32| {
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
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
        });
        tex.create_view(&wgpu::TextureViewDescriptor::default())
    };

    HdrTargets {
        hdr_view: mk("stage_hdr_color", width, height),
        tight_a_view: mk("bloom_tight_a", tight_w, tight_h),
        tight_b_view: mk("bloom_tight_b", tight_w, tight_h),
        wide_a_view: mk("bloom_wide_a", wide_w, wide_h),
        wide_b_view: mk("bloom_wide_b", wide_w, wide_h),
        tight_w,
        tight_h,
        wide_w,
        wide_h,
    }
}

fn build_bloom_steps(
    device: &wgpu::Device,
    bgl: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    targets: &HdrTargets,
    width: u32,
    height: u32,
) -> [BloomStep; 6] {
    let mk_step = |label: &str, src_view: &wgpu::TextureView, dir_thresh: [f32; 4]| {
        let params = BloomParams { dir_thresh };
        let params_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: bytemuck::bytes_of(&params),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(src_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: params_buf.as_entire_binding(),
                },
            ],
        });
        BloomStep {
            _params_buf: params_buf,
            bind_group,
        }
    };

    let wf = width.max(1) as f32;
    let hf = height.max(1) as f32;
    let tw = targets.tight_w as f32;
    let th = targets.tight_h as f32;
    let ww = targets.wide_w as f32;
    let wh = targets.wide_h as f32;

    [
        mk_step("bloom_0_bright_tight", &targets.hdr_view, [0.5 / wf, 0.5 / hf, 0.48, 0.35]),
        mk_step("bloom_1_blur_tight_h", &targets.tight_a_view, [1.0 / tw, 0.0, 0.0, 0.0]),
        mk_step("bloom_2_blur_tight_v", &targets.tight_b_view, [0.0, 1.0 / th, 0.0, 0.0]),
        mk_step("bloom_3_down_wide", &targets.tight_a_view, [0.5 / tw, 0.5 / th, 0.0, 0.001]),
        mk_step("bloom_4_blur_wide_h", &targets.wide_a_view, [1.0 / ww, 0.0, 0.0, 0.0]),
        mk_step("bloom_5_blur_wide_v", &targets.wide_b_view, [0.0, 1.0 / wh, 0.0, 0.0]),
    ]
}

fn build_post_bg(
    device: &wgpu::Device,
    bgl: &wgpu::BindGroupLayout,
    targets: &HdrTargets,
    sampler: &wgpu::Sampler,
    uniform_buf: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("stage_post_bg"),
        layout: bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&targets.hdr_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&targets.tight_a_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(&targets.wide_a_view),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: uniform_buf.as_entire_binding(),
            },
        ],
    })
}

fn create_depth_view(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("stage_depth"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: STAGE_DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}
