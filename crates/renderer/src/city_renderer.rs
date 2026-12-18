//! 統合ステージレンダラー: SCAN CITY 3D 都市背景＋歌詞パネル＋人型シルエット＋P0 検証シーン。
//!
//! リアルタイムプレビュー、PNG 連番、MP4 書き出しのすべてがこの `StageRenderer` を共有する。

use bytemuck::{Pod, Zeroable};
use camera_engine::EvaluatedCamera;
use stage_score::StageCue;
use wgpu::util::DeviceExt;

use crate::city_geometry::{CityVertex, LyricFacade, ScanCityGeometry};
use crate::lyric_wall::LyricWallRenderer;
use crate::scene::{DEPTH_FORMAT, SceneRenderer};
use crate::silhouette::build_performer_silhouette;
use crate::theme::{SceneMode, StageRenderOptions};

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct CityUniform {
    view_proj: [[f32; 4]; 4],
    cam_time: [f32; 4],
    stage_fx: [f32; 4],
    screen_cfg: [f32; 4],
    col_base: [f32; 4],
    col_accent: [f32; 4],
    col_sky_low: [f32; 4],
    col_sky_high: [f32; 4],
}

/// P1 SCAN CITY 都市背景＋歌詞＋シルエットと P0 検証シーンを切り替えて描画する統合レンダラー。
pub struct StageRenderer {
    debug_scene: SceneRenderer,
    sky_pipeline: wgpu::RenderPipeline,
    city_solid_pipeline: wgpu::RenderPipeline,
    city_line_pipeline: wgpu::RenderPipeline,
    city_uniform_buf: wgpu::Buffer,
    city_bg: wgpu::BindGroup,
    city_solid_vb: wgpu::Buffer,
    city_solid_count: u32,
    city_line_vb: wgpu::Buffer,
    city_line_count: u32,
    silhouette_vb: wgpu::Buffer,
    silhouette_count: u32,
    lyric_facades: Vec<LyricFacade>,
    lyric_wall: LyricWallRenderer,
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

        let city_uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("city_stage_uniform"),
            size: std::mem::size_of::<CityUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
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
            layout: &bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: city_uniform_buf.as_entire_binding(),
            }],
        });

        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("city_stage_layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });

        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/city.wgsl"));

        let sky_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("city_sky_pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_sky"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_sky"),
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

        let vlayout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<CityVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![
                0 => Float32x3,
                1 => Float32x3,
                2 => Float32x4
            ],
        };

        let city_solid_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("city_solid_pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_city"),
                compilation_options: Default::default(),
                buffers: &[Some(vlayout.clone())],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_city_solid"),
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

        let city_line_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("city_line_pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_city"),
                compilation_options: Default::default(),
                buffers: &[Some(vlayout)],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::LineList,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_city_line"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: color_format,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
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

        let geom = ScanCityGeometry::build(2026_1218);
        let city_solid_vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("city_solid_vb"),
            contents: bytemuck::cast_slice(&geom.solid_vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let city_line_vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("city_line_vb"),
            contents: bytemuck::cast_slice(&geom.line_vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });

        let sil = build_performer_silhouette();
        let silhouette_vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("performer_silhouette_vb"),
            contents: bytemuck::cast_slice(&sil),
            usage: wgpu::BufferUsages::VERTEX,
        });

        let lyric_wall = LyricWallRenderer::new(device, color_format);
        let depth_view = create_depth_view(device, w, h);

        Self {
            debug_scene,
            sky_pipeline,
            city_solid_pipeline,
            city_line_pipeline,
            city_uniform_buf,
            city_bg,
            city_solid_vb,
            city_solid_count: geom.solid_vertices.len() as u32,
            city_line_vb,
            city_line_count: geom.line_vertices.len() as u32,
            silhouette_vb,
            silhouette_count: sil.len() as u32,
            lyric_facades: geom.lyric_facades,
            lyric_wall,
            depth_view,
            width: w,
            height: h,
        }
    }

    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        self.debug_scene.resize(device, w, h);
        if w != self.width || h != self.height {
            self.width = w;
            self.height = h;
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
                if cue.is_final_chorus { 1.0 } else { 0.0 },
            ],
            col_base: [base[0], base[1], base[2], 1.0],
            col_accent: [accent[0], accent[1], accent[2], 1.0],
            col_sky_low: [sky_low[0], sky_low[1], sky_low[2], 1.0],
            col_sky_high: [sky_high[0], sky_high[1], sky_high[2], 1.0],
        };
        queue.write_buffer(&self.city_uniform_buf, 0, bytemuck::bytes_of(&uniform));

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

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("scan_city_stage_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color_view,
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

        // 1. 空グラデーション
        pass.set_bind_group(0, &self.city_bg, &[]);
        pass.set_pipeline(&self.sky_pipeline);
        pass.draw(0..3, 0..1);

        // 2. 3D ビル本体＋ステージ床面（深度書き込み）
        pass.set_pipeline(&self.city_solid_pipeline);
        pass.set_vertex_buffer(0, self.city_solid_vb.slice(..));
        pass.draw(0..self.city_solid_count, 0..1);

        // 3. ネオン稜線＋ステージ接地リング＋都市グリッド（加算）
        pass.set_pipeline(&self.city_line_pipeline);
        pass.set_vertex_buffer(0, self.city_line_vb.slice(..));
        pass.draw(0..self.city_line_count, 0..1);

        // 4. ビル側面 3D 歌詞パネル（オン時のみ、中央セーフゾーン外の正面ビルへ）
        if draw_lyric {
            self.lyric_wall.draw(&mut pass);
        }

        // 5. 人型シルエットプレビュー（オン時のみ、最後に描いて前景モデルとの重なりを確認）
        if options.silhouette_enabled {
            pass.set_bind_group(0, &self.city_bg, &[]);
            pass.set_pipeline(&self.city_solid_pipeline);
            pass.set_vertex_buffer(0, self.silhouette_vb.slice(..));
            pass.draw(0..self.silhouette_count, 0..1);
        }
    }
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
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}
