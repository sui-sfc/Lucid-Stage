//! 検証用 3D シーンのジオメトリ構築（仕様書 6.4・10.2 節）。
//!
//! すべてのオブジェクト位置は MMD 座標系で定義し、`CoordinateConverter::mmd_point_to_lucid` を
//! 経由して Lucid 内部座標系へ変換して配置する。

use bytemuck::{Pod, Zeroable};
use camera_engine::CoordinateConverter;
use glam::Vec3;

/// GPU 頂点フォーマット（ソリッド・ライン共通）。
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct SceneVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub color: [f32; 4],
}

/// 仕様書 6.4 の座標系検証用基準点（MMD 座標系）。
pub const REFERENCE_POINTS_MMD: [(&str, [f32; 3]); 4] = [
    ("Origin", [0.0, 0.0, 0.0]),
    ("Right(+10,0,0)", [10.0, 0.0, 0.0]),
    ("Up(0,+10,0)", [0.0, 10.0, 0.0]),
    ("Forward(0,0,+10)", [0.0, 0.0, 10.0]),
];

/// 静的検証シーンのメッシュデータ。
pub struct DebugSceneGeometry {
    pub solid_vertices: Vec<SceneVertex>,
    pub line_vertices: Vec<SceneVertex>,
}

impl DebugSceneGeometry {
    /// 仕様書 10.2 の必須オブジェクトをすべて配置した検証シーンを構築する。
    pub fn build_verification_scene() -> Self {
        let mut solid = Vec::new();
        let mut lines = Vec::new();

        // 1. 床面グリッド (y = 0, MMD 座標 -50..=50, 5 間隔 / 10 間隔を強調)
        build_floor_grid(&mut lines, 50, 5);

        // 2. XYZ 座標軸 (原点から長さ 20: +X=赤, +Y=緑, +Z=青)
        push_mmd_line(
            &mut lines,
            Vec3::ZERO,
            Vec3::new(20.0, 0.0, 0.0),
            [1.0, 0.15, 0.15, 1.0],
        );
        push_mmd_line(
            &mut lines,
            Vec3::ZERO,
            Vec3::new(0.0, 20.0, 0.0),
            [0.15, 1.0, 0.25, 1.0],
        );
        push_mmd_line(
            &mut lines,
            Vec3::ZERO,
            Vec3::new(0.0, 0.0, 20.0),
            [0.2, 0.45, 1.0, 1.0],
        );

        // 3. 原点キューブ (0, 0, 0), 1辺 2.0
        push_mmd_cube(&mut solid, Vec3::ZERO, Vec3::splat(2.0), [0.95, 0.95, 0.95, 1.0]);

        // 4. 仕様書 6.4 基準オブジェクト: Right(10,0,0), Up(0,10,0), Forward(0,0,10)
        push_mmd_cube(
            &mut solid,
            Vec3::new(10.0, 0.0, 0.0),
            Vec3::splat(2.0),
            [0.95, 0.25, 0.25, 1.0],
        );
        push_mmd_cube(
            &mut solid,
            Vec3::new(0.0, 10.0, 0.0),
            Vec3::splat(2.0),
            [0.25, 0.95, 0.35, 1.0],
        );
        push_mmd_cube(
            &mut solid,
            Vec3::new(0.0, 0.0, 10.0),
            Vec3::splat(2.0),
            [0.25, 0.5, 0.98, 1.0],
        );

        // 5. 遠近感確認用の複数立方体（左右対称・手前/奥）
        let perspective_cubes = [
            (Vec3::new(-15.0, 2.0, 15.0), Vec3::splat(4.0), [0.95, 0.65, 0.2, 1.0]),
            (Vec3::new(15.0, 2.0, 15.0), Vec3::splat(4.0), [0.2, 0.85, 0.85, 1.0]),
            (Vec3::new(-15.0, 2.0, 40.0), Vec3::splat(4.0), [0.85, 0.45, 0.15, 1.0]),
            (Vec3::new(15.0, 2.0, 40.0), Vec3::splat(4.0), [0.15, 0.65, 0.75, 1.0]),
        ];
        for (center, size, color) in perspective_cubes {
            push_mmd_cube(&mut solid, center, size, color);
        }

        // 6. 回転・投影確認用の球体 (MMD (-10, 10, 0), 半径 2.5)
        push_mmd_uv_sphere(
            &mut solid,
            Vec3::new(-10.0, 10.0, 0.0),
            2.5,
            24,
            16,
            [0.9, 0.35, 0.85, 1.0],
        );

        // 7. 奥行き方向の目印 (MMD +Z 方向に z = 10, 20, 30, 40, 50 の柱)
        for i in 1..=5 {
            let z = (i * 10) as f32;
            let shade = 0.35 + 0.12 * (i as f32);
            push_mmd_cube(
                &mut solid,
                Vec3::new(6.0, 2.5, z),
                Vec3::new(1.0, 5.0, 1.0),
                [shade, shade, 0.95, 1.0],
            );
            push_mmd_cube(
                &mut solid,
                Vec3::new(-6.0, 2.5, z),
                Vec3::new(1.0, 5.0, 1.0),
                [0.95, shade, shade, 1.0],
            );
        }

        Self {
            solid_vertices: solid,
            line_vertices: lines,
        }
    }
}

/// カメラ注視点マーカー（クロスヘア）の動的ライン頂点を Lucid ワールド座標で生成する。
pub fn build_target_marker_lines(target_lucid: Vec3, half_extent: f32) -> [SceneVertex; 6] {
    let color = [1.0, 0.92, 0.15, 1.0];
    let n = [0.0, 1.0, 0.0];
    let mk = |p: Vec3| SceneVertex {
        position: p.to_array(),
        normal: n,
        color,
    };
    [
        mk(target_lucid - Vec3::X * half_extent),
        mk(target_lucid + Vec3::X * half_extent),
        mk(target_lucid - Vec3::Y * half_extent),
        mk(target_lucid + Vec3::Y * half_extent),
        mk(target_lucid - Vec3::Z * half_extent),
        mk(target_lucid + Vec3::Z * half_extent),
    ]
}

fn build_floor_grid(lines: &mut Vec<SceneVertex>, extent: i32, step: i32) {
    let minor = [0.24, 0.26, 0.30, 1.0];
    let major = [0.42, 0.45, 0.52, 1.0];
    let ext_f = extent as f32;

    let mut v = -extent;
    while v <= extent {
        let color = if v % (step * 2) == 0 { major } else { minor };
        let vf = v as f32;
        if v != 0 {
            push_mmd_line(lines, Vec3::new(vf, 0.0, -ext_f), Vec3::new(vf, 0.0, ext_f), color);
            push_mmd_line(lines, Vec3::new(-ext_f, 0.0, vf), Vec3::new(ext_f, 0.0, vf), color);
        } else {
            // 原点を通る負方向軸のグリッド線
            push_mmd_line(lines, Vec3::new(0.0, 0.0, -ext_f), Vec3::ZERO, major);
            push_mmd_line(lines, Vec3::new(-ext_f, 0.0, 0.0), Vec3::ZERO, major);
        }
        v += step;
    }
}

fn push_mmd_line(out: &mut Vec<SceneVertex>, a_mmd: Vec3, b_mmd: Vec3, color: [f32; 4]) {
    let a = CoordinateConverter::mmd_point_to_lucid(a_mmd);
    let b = CoordinateConverter::mmd_point_to_lucid(b_mmd);
    let n = [0.0, 1.0, 0.0];
    out.push(SceneVertex {
        position: a.to_array(),
        normal: n,
        color,
    });
    out.push(SceneVertex {
        position: b.to_array(),
        normal: n,
        color,
    });
}

fn push_mmd_cube(out: &mut Vec<SceneVertex>, center_mmd: Vec3, size: Vec3, color: [f32; 4]) {
    let center = CoordinateConverter::mmd_point_to_lucid(center_mmd);
    let h = size * 0.5;

    let faces: [([Vec3; 4], Vec3); 6] = [
        // +Z
        (
            [
                Vec3::new(-h.x, -h.y, h.z),
                Vec3::new(h.x, -h.y, h.z),
                Vec3::new(h.x, h.y, h.z),
                Vec3::new(-h.x, h.y, h.z),
            ],
            Vec3::Z,
        ),
        // -Z
        (
            [
                Vec3::new(h.x, -h.y, -h.z),
                Vec3::new(-h.x, -h.y, -h.z),
                Vec3::new(-h.x, h.y, -h.z),
                Vec3::new(h.x, h.y, -h.z),
            ],
            -Vec3::Z,
        ),
        // +X
        (
            [
                Vec3::new(h.x, -h.y, h.z),
                Vec3::new(h.x, -h.y, -h.z),
                Vec3::new(h.x, h.y, -h.z),
                Vec3::new(h.x, h.y, h.z),
            ],
            Vec3::X,
        ),
        // -X
        (
            [
                Vec3::new(-h.x, -h.y, -h.z),
                Vec3::new(-h.x, -h.y, h.z),
                Vec3::new(-h.x, h.y, h.z),
                Vec3::new(-h.x, h.y, -h.z),
            ],
            -Vec3::X,
        ),
        // +Y
        (
            [
                Vec3::new(-h.x, h.y, h.z),
                Vec3::new(h.x, h.y, h.z),
                Vec3::new(h.x, h.y, -h.z),
                Vec3::new(-h.x, h.y, -h.z),
            ],
            Vec3::Y,
        ),
        // -Y
        (
            [
                Vec3::new(-h.x, -h.y, -h.z),
                Vec3::new(h.x, -h.y, -h.z),
                Vec3::new(h.x, -h.y, h.z),
                Vec3::new(-h.x, -h.y, h.z),
            ],
            -Vec3::Y,
        ),
    ];

    for (quad, normal) in faces {
        let n = normal.to_array();
        let v = quad.map(|p| SceneVertex {
            position: (center + p).to_array(),
            normal: n,
            color,
        });
        out.extend_from_slice(&[v[0], v[1], v[2], v[0], v[2], v[3]]);
    }
}

fn push_mmd_uv_sphere(
    out: &mut Vec<SceneVertex>,
    center_mmd: Vec3,
    radius: f32,
    segments: u32,
    rings: u32,
    color: [f32; 4],
) {
    let center = CoordinateConverter::mmd_point_to_lucid(center_mmd);
    let vertex_at = |ring: u32, seg: u32| -> SceneVertex {
        let v = (ring as f32) / (rings as f32);
        let u = (seg as f32) / (segments as f32);
        let phi = v * std::f32::consts::PI;
        let theta = u * std::f32::consts::TAU;
        let n = Vec3::new(
            phi.sin() * theta.cos(),
            phi.cos(),
            phi.sin() * theta.sin(),
        );
        SceneVertex {
            position: (center + n * radius).to_array(),
            normal: n.to_array(),
            color,
        }
    };

    for r in 0..rings {
        for s in 0..segments {
            let v00 = vertex_at(r, s);
            let v10 = vertex_at(r + 1, s);
            let v11 = vertex_at(r + 1, s + 1);
            let v01 = vertex_at(r, s + 1);
            out.extend_from_slice(&[v00, v10, v11, v00, v11, v01]);
        }
    }
}
