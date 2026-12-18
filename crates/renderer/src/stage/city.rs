//! 都市背景: ビルの配置（GPU 非依存・種から決定的に作る）と、空・床・ビルの描画。

use bytemuck::{Pod, Zeroable};
use glam::{Vec2, Vec3};
use wgpu::util::DeviceExt;

use super::{ALPHA_BLEND, HDR_FORMAT, depth_state, msaa, shader};

/// ビル 1 棟（Lucid 右手系、底面は y = 0）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Building {
    pub center: Vec2,
    pub half: Vec2,
    pub height: f32,
    pub seed: f32,
    /// 0..1。0.6 以上は窓を基調色で光らせる
    pub tint: f32,
}

impl Building {
    /// 側面 4 枚: (面の中心, 外向き法線, 面の横方向, 面の幅)
    pub fn faces(&self) -> [(Vec3, Vec3, Vec3, f32); 4] {
        let c = Vec3::new(self.center.x, self.height * 0.5, self.center.y);
        let (hx, hz) = (self.half.x, self.half.y);
        [
            (c + Vec3::X * hx, Vec3::X, -Vec3::Z, hz * 2.0),
            (c - Vec3::X * hx, -Vec3::X, Vec3::Z, hz * 2.0),
            (c + Vec3::Z * hz, Vec3::Z, Vec3::X, hx * 2.0),
            (c - Vec3::Z * hz, -Vec3::Z, -Vec3::X, hx * 2.0),
        ]
    }
}

#[derive(Debug, Clone)]
pub struct CityLayout {
    pub buildings: Vec<Building>,
    /// ステージ（モデルが立つ広場）の半径。ここにはビルを置かない
    pub plaza_radius: f32,
}

/// 決定的な疑似乱数（xorshift）。
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
}

impl CityLayout {
    /// 街区グリッドにビルを並べる（中央の広場は空ける）。
    pub fn generate(seed: u64, plaza_radius: f32) -> Self {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let block = 260.0f32;
        let street = 70.0;
        let extent = 4600.0;
        let n = (extent / block) as i32;
        let mut buildings = Vec::new();
        for bx in -n..=n {
            for bz in -n..=n {
                let origin = Vec2::new(bx as f32 * block, bz as f32 * block);
                let inner = block - street;
                // 街区を 1〜2 × 1〜2 に分ける
                let sx = 1 + (rng.next() * 2.0) as i32;
                let sz = 1 + (rng.next() * 2.0) as i32;
                for ix in 0..sx {
                    for iz in 0..sz {
                        let cw = inner / sx as f32;
                        let cd = inner / sz as f32;
                        let c = origin
                            + Vec2::new(
                                -inner * 0.5 + cw * (ix as f32 + 0.5),
                                -inner * 0.5 + cd * (iz as f32 + 0.5),
                            );
                        let half = Vec2::new(
                            cw * (0.36 + 0.12 * rng.next()),
                            cd * (0.36 + 0.12 * rng.next()),
                        );
                        let d = c.length();
                        if d - half.length() < plaza_radius || d > extent {
                            rng.next();
                            rng.next();
                            continue;
                        }
                        // 広場の近くは低く、遠いほど高い摩天楼
                        let near = ((d - plaza_radius) / 1200.0).clamp(0.0, 1.0);
                        let h = 120.0 + rng.next().powf(1.6) * (300.0 + 2200.0 * near);
                        buildings.push(Building {
                            center: c,
                            half,
                            height: h,
                            seed: rng.next(),
                            tint: rng.next(),
                        });
                    }
                }
            }
        }
        Self {
            buildings,
            plaza_radius,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CubeVertex {
    pos: [f32; 3],
    normal: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Instance {
    center_size: [f32; 4],
    height_seed: [f32; 4],
}

/// 底面中心が原点・高さ 1 の立方体（外向き反時計回り、Lucid 右手系）。
fn cube() -> Vec<CubeVertex> {
    let faces = [
        (Vec3::X, Vec3::NEG_Z, Vec3::Y),
        (Vec3::NEG_X, Vec3::Z, Vec3::Y),
        (Vec3::Z, Vec3::X, Vec3::Y),
        (Vec3::NEG_Z, Vec3::NEG_X, Vec3::Y),
        (Vec3::Y, Vec3::X, Vec3::NEG_Z),
    ];
    let mut v = Vec::new();
    for (n, u, w) in faces {
        let c = n * 0.5;
        let corner = |a: f32, b: f32| {
            let p = c + u * (a * 0.5) + w * (b * 0.5) + Vec3::Y * 0.5;
            CubeVertex {
                pos: p.to_array(),
                normal: n.to_array(),
            }
        };
        let q = [
            corner(-1.0, -1.0),
            corner(1.0, -1.0),
            corner(1.0, 1.0),
            corner(-1.0, 1.0),
        ];
        v.extend([q[0], q[1], q[2], q[0], q[2], q[3]]);
    }
    v
}

pub(crate) struct CityGpu {
    sky: wgpu::RenderPipeline,
    ground: wgpu::RenderPipeline,
    building: wgpu::RenderPipeline,
    cube: wgpu::Buffer,
    cube_count: u32,
    instances: wgpu::Buffer,
    instance_count: u32,
}

impl CityGpu {
    pub(crate) fn new(
        device: &wgpu::Device,
        globals: &wgpu::BindGroupLayout,
        layout: &CityLayout,
    ) -> Self {
        let module = shader(
            device,
            "city.wgsl",
            include_str!("../shaders/stage/city.wgsl"),
        );
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("city_layout"),
            bind_group_layouts: &[Some(globals)],
            immediate_size: 0,
        });
        let target = |blend| {
            [Some(wgpu::ColorTargetState {
                format: HDR_FORMAT,
                blend,
                write_mask: wgpu::ColorWrites::ALL,
            })]
        };
        let pipe = |vs: &str,
                    fs: &str,
                    buffers: &[Option<wgpu::VertexBufferLayout>],
                    depth,
                    blend,
                    cull| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(vs),
                layout: Some(&pl),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers,
                },
                primitive: wgpu::PrimitiveState {
                    cull_mode: cull,
                    ..Default::default()
                },
                depth_stencil: Some(depth),
                multisample: msaa(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &target(blend),
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let sky = pipe(
            "vs_sky",
            "fs_sky",
            &[],
            depth_state(false, wgpu::CompareFunction::Always),
            None,
            None,
        );
        let ground = pipe(
            "vs_ground",
            "fs_ground",
            &[],
            depth_state(true, wgpu::CompareFunction::LessEqual),
            Some(ALPHA_BLEND),
            None,
        );
        let building_buffers = [
            Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<CubeVertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3],
            }),
            Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Instance>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array![2 => Float32x4, 3 => Float32x4],
            }),
        ];
        let building = pipe(
            "vs_building",
            "fs_building",
            &building_buffers,
            depth_state(true, wgpu::CompareFunction::LessEqual),
            None,
            Some(wgpu::Face::Back),
        );
        let verts = cube();
        let cube_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("city_cube"),
            contents: bytemuck::cast_slice(&verts),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let inst: Vec<Instance> = layout
            .buildings
            .iter()
            .map(|b| Instance {
                center_size: [b.center.x, b.center.y, b.half.x, b.half.y],
                height_seed: [b.height, b.seed, b.tint, 0.0],
            })
            .collect();
        let fallback = [Instance::zeroed()];
        let instances = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("city_instances"),
            contents: bytemuck::cast_slice(if inst.is_empty() {
                &fallback[..]
            } else {
                &inst
            }),
            usage: wgpu::BufferUsages::VERTEX,
        });
        Self {
            sky,
            ground,
            building,
            cube: cube_buf,
            cube_count: verts.len() as u32,
            instances,
            instance_count: inst.len() as u32,
        }
    }

    pub(crate) fn draw_sky<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        pass.set_pipeline(&self.sky);
        pass.draw(0..3, 0..1);
    }

    pub(crate) fn draw_ground<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        pass.set_pipeline(&self.ground);
        pass.draw(0..6, 0..1);
    }

    pub(crate) fn draw_buildings<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        if self.instance_count == 0 {
            return;
        }
        pass.set_pipeline(&self.building);
        pass.set_vertex_buffer(0, self.cube.slice(..));
        pass.set_vertex_buffer(1, self.instances.slice(..));
        pass.draw(0..self.cube_count, 0..self.instance_count);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_is_deterministic_and_keeps_plaza_clear() {
        let a = CityLayout::generate(7, 260.0);
        let b = CityLayout::generate(7, 260.0);
        assert_eq!(a.buildings, b.buildings);
        assert!(a.buildings.len() > 300);
        for bld in &a.buildings {
            assert!(bld.center.length() - bld.half.length() >= 260.0);
            assert!(bld.height > 0.0);
        }
    }

    #[test]
    fn cube_faces_point_outward_ccw() {
        for t in cube().chunks(3) {
            let [a, b, c] = [t[0].pos, t[1].pos, t[2].pos].map(Vec3::from);
            let n = (b - a).cross(c - a).normalize();
            assert!(n.dot(Vec3::from(t[0].normal)) > 0.99);
        }
    }
}
