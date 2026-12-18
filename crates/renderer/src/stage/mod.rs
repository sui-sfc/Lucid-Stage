//! Stage レンダラー: PMX モデル + 都市背景 + 歌詞 + ブルームを 1 枚の絵にする。
//!
//! GUI プレビューと MP4 書き出しで同じものを使う。色は MMD と同じく表示空間（ガンマ）のまま計算し、
//! 最後の合成で出力形式（sRGB かどうか）に合わせる。

pub mod city;
pub mod model;
pub mod offscreen;
pub mod placement;
mod post;
pub mod text;

use bytemuck::{Pod, Zeroable};
use camera_engine::EvaluatedCamera;
use glam::{Mat4, Vec3};

pub use city::{Building, CityLayout};
pub use model::ModelGpu;
pub use offscreen::StageOffscreen;
pub use placement::{LyricPlacement, lyric_corners, model_screen_rect, place_lyric};
pub use text::{GlyphRaster, LyricQuad, split_rows};

pub const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
pub const STAGE_DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth24PlusStencil8;
pub const MSAA: u32 = 4;

/// 1 フレームの見た目（曲の演出から毎フレーム決まる値）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StageLook {
    /// 基調色・アクセント色（表示空間 RGB 0..1）
    pub base: [f32; 3],
    pub accent: [f32; 3],
    /// 演出の出力 0..1（サビで上がり、間奏で下がる）
    pub power: f32,
    /// 拍のパルス 0..1
    pub beat: f32,
    /// 背景の明度上限（モデルが埋もれないように）
    pub background_max: f32,
    pub model_brightness: f32,
    pub rim: f32,
    pub shadow: f32,
    pub reflection: f32,
    pub bloom: f32,
    pub fog: f32,
    /// スキャンラインの位置 0..1（時間とともに進む）
    pub scan: f32,
}

impl Default for StageLook {
    fn default() -> Self {
        Self {
            base: [0.25, 0.75, 1.0],
            accent: [1.0, 0.35, 0.75],
            power: 0.5,
            beat: 0.0,
            background_max: 0.75,
            model_brightness: 1.0,
            rim: 0.25,
            shadow: 0.45,
            reflection: 0.28,
            bloom: 0.6,
            fog: 0.00035,
            scan: 0.0,
        }
    }
}

/// 描画するモデルの姿勢（`model_engine::Animator::evaluate` の結果）。
pub struct ModelPose<'a> {
    pub skin: &'a [Mat4],
    pub positions: &'a [Vec3],
    pub positions_changed: bool,
}

pub struct StageFrame<'a> {
    pub camera: &'a EvaluatedCamera,
    pub time: f32,
    pub look: StageLook,
    pub model: Option<ModelPose<'a>>,
    /// 中央セーフゾーン（画素, x0 y0 x1 y1）。モデルの画面上の範囲
    pub safe_rect: [f32; 4],
    pub lyrics: &'a [LyricQuad],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Globals {
    view_proj: [[f32; 4]; 4],
    inv_view_proj: [[f32; 4]; 4],
    camera_pos: [f32; 4],
    light_dir: [f32; 4],
    base_color: [f32; 4],
    accent_color: [f32; 4],
    params: [f32; 4],
    model_params: [f32; 4],
    safe_rect: [f32; 4],
    screen: [f32; 4],
}

/// 光の来る方向（Lucid 右手系）。MMD の既定照明 (-0.5, -1, 0.5) の逆向きを z 反転したもの。
pub const LIGHT_DIR: Vec3 = Vec3::new(0.5, 1.0, 0.5);

pub(crate) const COMMON_WGSL: &str = include_str!("../shaders/stage/common.wgsl");

pub(crate) fn shader(device: &wgpu::Device, label: &str, body: &str) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(format!("{COMMON_WGSL}\n{body}").into()),
    })
}

pub(crate) fn depth_state(write: bool, compare: wgpu::CompareFunction) -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: STAGE_DEPTH_FORMAT,
        depth_write_enabled: Some(write),
        depth_compare: Some(compare),
        stencil: Default::default(),
        bias: Default::default(),
    }
}

pub(crate) fn msaa() -> wgpu::MultisampleState {
    wgpu::MultisampleState {
        count: MSAA,
        ..Default::default()
    }
}

pub(crate) const ALPHA_BLEND: wgpu::BlendState = wgpu::BlendState::ALPHA_BLENDING;
pub(crate) const PREMUL_BLEND: wgpu::BlendState = wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING;

struct Targets {
    msaa_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    resolve_view: wgpu::TextureView,
}

fn tex(
    device: &wgpu::Device,
    w: u32,
    h: u32,
    format: wgpu::TextureFormat,
    samples: u32,
    usage: wgpu::TextureUsages,
) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("stage_target"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

impl Targets {
    fn new(device: &wgpu::Device, w: u32, h: u32) -> Self {
        let ra = wgpu::TextureUsages::RENDER_ATTACHMENT;
        Self {
            msaa_view: tex(device, w, h, HDR_FORMAT, MSAA, ra),
            depth_view: tex(device, w, h, STAGE_DEPTH_FORMAT, MSAA, ra),
            resolve_view: tex(
                device,
                w,
                h,
                HDR_FORMAT,
                1,
                ra | wgpu::TextureUsages::TEXTURE_BINDING,
            ),
        }
    }
}

pub struct StageRenderer {
    globals_buf: wgpu::Buffer,
    globals_bgl: wgpu::BindGroupLayout,
    globals_bg: wgpu::BindGroup,
    bone_buf: wgpu::Buffer,
    city: city::CityGpu,
    model: Option<ModelGpu>,
    lyrics: text::LyricGpu,
    post: post::Post,
    targets: Targets,
    width: u32,
    height: u32,
}

impl StageRenderer {
    pub fn new(
        device: &wgpu::Device,
        out_format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        layout: &CityLayout,
    ) -> Self {
        let (w, h) = (width.max(1), height.max(1));
        let globals_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("stage_globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("stage_globals_bgl"),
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
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let bone_buf = Self::bone_buffer(device, 1);
        let globals_bg = Self::globals_bind_group(device, &globals_bgl, &globals_buf, &bone_buf);
        Self {
            city: city::CityGpu::new(device, &globals_bgl, layout),
            lyrics: text::LyricGpu::new(device, &globals_bgl),
            post: post::Post::new(device, out_format, w, h),
            targets: Targets::new(device, w, h),
            model: None,
            globals_buf,
            globals_bgl,
            globals_bg,
            bone_buf,
            width: w,
            height: h,
        }
    }

    fn bone_buffer(device: &wgpu::Device, n: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("stage_bones"),
            size: (n.max(1) * 64) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn globals_bind_group(
        device: &wgpu::Device,
        bgl: &wgpu::BindGroupLayout,
        g: &wgpu::Buffer,
        bones: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("stage_globals_bg"),
            layout: bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: g.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: bones.as_entire_binding(),
                },
            ],
        })
    }

    /// モデルを GPU に載せる（`None` で背景のみ）。
    pub fn set_model(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        model: Option<ModelGpu>,
    ) {
        let _ = queue;
        let n = model.as_ref().map_or(1, ModelGpu::bone_count);
        self.bone_buf = Self::bone_buffer(device, n);
        self.globals_bg =
            Self::globals_bind_group(device, &self.globals_bgl, &self.globals_buf, &self.bone_buf);
        self.model = model;
    }

    /// 歌詞のフォントを設定する（`None` なら歌詞は描かない）。
    pub fn set_font(&mut self, raster: Option<GlyphRaster>) {
        self.lyrics.set_font(raster);
    }

    pub fn has_font(&self) -> bool {
        self.lyrics.has_font()
    }

    /// 歌詞 1 行の文字画像の縦横比（横 / 縦）。フォントが無ければ `None`。
    pub fn lyric_aspect(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        key: u64,
        text: &str,
        vertical: bool,
    ) -> Option<f32> {
        self.lyrics.aspect(device, queue, key, text, vertical)
    }

    pub fn globals_layout(&self) -> &wgpu::BindGroupLayout {
        &self.globals_bgl
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let (w, h) = (width.max(1), height.max(1));
        if (w, h) != (self.width, self.height) {
            self.width = w;
            self.height = h;
            self.targets = Targets::new(device, w, h);
            self.post.resize(device, w, h);
        }
    }

    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        out_view: &wgpu::TextureView,
        frame: &StageFrame,
    ) {
        let l = &frame.look;
        let cam = frame.camera;
        let globals = Globals {
            view_proj: cam.view_proj.to_cols_array_2d(),
            inv_view_proj: cam.view_proj.inverse().to_cols_array_2d(),
            camera_pos: cam.state.camera_position.extend(1.0).to_array(),
            light_dir: LIGHT_DIR.normalize().extend(0.0).to_array(),
            base_color: Vec3::from(l.base).extend(1.0).to_array(),
            accent_color: Vec3::from(l.accent).extend(1.0).to_array(),
            params: [frame.time, l.power, l.beat, l.background_max],
            model_params: [l.model_brightness, l.rim, l.shadow, l.reflection],
            safe_rect: frame.safe_rect,
            screen: [self.width as f32, self.height as f32, l.fog, l.scan],
        };
        queue.write_buffer(&self.globals_buf, 0, bytemuck::bytes_of(&globals));

        let draw_model = match (&mut self.model, &frame.model) {
            (Some(m), Some(pose)) => {
                let n = m.bone_count().min(pose.skin.len());
                let mats: Vec<[[f32; 4]; 4]> =
                    pose.skin[..n].iter().map(Mat4::to_cols_array_2d).collect();
                queue.write_buffer(&self.bone_buf, 0, bytemuck::cast_slice(&mats));
                m.update_positions(queue, pose.positions, pose.positions_changed);
                true
            }
            _ => false,
        };
        self.lyrics.prepare(device, queue, frame.lyrics);

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("stage_scene"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.targets.msaa_view,
                    depth_slice: None,
                    resolve_target: Some(&self.targets.resolve_view),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.targets.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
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
            pass.set_bind_group(0, &self.globals_bg, &[]);
            self.city.draw_sky(&mut pass);
            if draw_model && l.reflection > 0.0 {
                self.model.as_ref().unwrap().draw_mirror(&mut pass);
            }
            self.city.draw_buildings(&mut pass);
            self.city.draw_ground(&mut pass);
            if draw_model {
                let m = self.model.as_ref().unwrap();
                if l.shadow > 0.0 {
                    m.draw_shadow(&mut pass);
                }
                m.draw(&mut pass);
            }
            self.lyrics.draw(&mut pass);
        }
        self.post.run(
            device,
            queue,
            encoder,
            &self.targets.resolve_view,
            out_view,
            l.bloom,
        );
    }
}
