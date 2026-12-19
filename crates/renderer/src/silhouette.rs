//! 中央ステージに立つ人型シルエット（仕様書 7 節）。
//!
//! MMD 標準モデル相当の高さ (~16.0 MMD 単位、足元 y=0、正面 -Z) で構成し、
//! 歌詞・光・明度上限との干渉をプレビューで確認できる。

use bytemuck::{Pod, Zeroable};
use camera_engine::CoordinateConverter;
use glam::Vec3;

/// シルエットと高台の頂点（Lucid 右手系、MMD 単位）。
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct CityVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    /// `[0.0, 0.0, 3.0, 0.0]`（予備）
    pub uv_meta: [f32; 4],
}
/// モデルが立つ空中の円盤の半径と、街の地面からの高さ（MMD 単位）。`show` の換算で街と合わせる。
/// モデルが立つ高台の半径と高さ（MMD 単位）。街は高台の下に広がる（`show` の換算で一致させる）。
pub const PLATEAU_RADIUS: f32 = 45.0;
pub const PLATEAU_DEPTH: f32 = 60.0;
/// 空中に浮かぶ円盤の厚み (MMD 単位)
pub const DISC_THICKNESS: f32 = 2.5;

/// 高台（上面 y=0 の円盤 + 崖）。
pub fn build_plateau() -> Vec<CityVertex> {
    let steps = 128;
    let mut out = Vec::with_capacity(steps * 12);
    let v = |p: Vec3, n: Vec3| CityVertex {
        position: CoordinateConverter::mmd_point_to_lucid(p).to_array(),
        normal: CoordinateConverter::mmd_dir_to_lucid(n).to_array(),
        uv_meta: [0.0, 0.0, MAT_PLATEAU, 0.0],
    };
    let rim = |i: usize, y: f32| {
        let a = (i % steps) as f32 / steps as f32 * std::f32::consts::TAU;
        Vec3::new(a.cos() * PLATEAU_RADIUS, y, a.sin() * PLATEAU_RADIUS)
    };
    let bottom = Vec3::new(0.0, -DISC_THICKNESS, 0.0);
    for i in 0..steps {
        let (p0, p1) = (rim(i, 0.0), rim(i + 1, 0.0));
        let (q0, q1) = (rim(i, -DISC_THICKNESS), rim(i + 1, -DISC_THICKNESS));
        // 上面
        out.extend([v(Vec3::ZERO, Vec3::Y), v(p0, Vec3::Y), v(p1, Vec3::Y)]);
        // 縁
        let n = ((p0 + p1) * 0.5).normalize();
        out.extend([v(p0, n), v(p1, n), v(q1, n), v(p0, n), v(q1, n), v(q0, n)]);
        // 底面
        out.extend([v(bottom, -Vec3::Y), v(q1, -Vec3::Y), v(q0, -Vec3::Y)]);
    }
    out
}

const MAT_SILHOUETTE: f32 = 3.0;
/// 高台: 縁の光なしの暗い地面（街の線画に馴染ませる）
const MAT_PLATEAU: f32 = 4.0;

/// MMD 座標系の原点 `(0, 0, 0)` に立つ人型シルエットメッシュを生成する。
pub fn build_performer_silhouette() -> Vec<CityVertex> {
    let mut out = Vec::new();

    // 脚（左右）
    push_mmd_box(
        &mut out,
        Vec3::new(-0.95, 3.9, 0.0),
        Vec3::new(1.0, 7.8, 1.1),
    );
    push_mmd_box(
        &mut out,
        Vec3::new(0.95, 3.9, 0.0),
        Vec3::new(1.0, 7.8, 1.1),
    );
    // 足元ベース（接地確認用）
    push_mmd_box(
        &mut out,
        Vec3::new(-0.95, 0.35, -0.35),
        Vec3::new(1.1, 0.7, 1.9),
    );
    push_mmd_box(
        &mut out,
        Vec3::new(0.95, 0.35, -0.35),
        Vec3::new(1.1, 0.7, 1.9),
    );

    // スカート／腰まわり
    push_mmd_frustum(&mut out, Vec3::new(0.0, 6.4, 0.0), 2.55, 1.55, 2.8, 16);

    // 胴体・肩
    push_mmd_box(
        &mut out,
        Vec3::new(0.0, 10.6, 0.0),
        Vec3::new(2.7, 3.2, 1.5),
    );
    push_mmd_box(
        &mut out,
        Vec3::new(0.0, 12.2, 0.0),
        Vec3::new(3.6, 0.9, 1.4),
    );

    // 腕（やや外向きに自然な立ち姿）
    push_mmd_box(
        &mut out,
        Vec3::new(-2.15, 10.2, 0.0),
        Vec3::new(0.75, 4.4, 0.8),
    );
    push_mmd_box(
        &mut out,
        Vec3::new(2.15, 10.2, 0.0),
        Vec3::new(0.75, 4.4, 0.8),
    );

    // 首・頭部
    push_mmd_box(
        &mut out,
        Vec3::new(0.0, 12.95, 0.0),
        Vec3::new(0.75, 0.9, 0.75),
    );
    push_mmd_sphere(&mut out, Vec3::new(0.0, 14.55, 0.0), 1.35, 16, 12);

    // ツインテール風シルエットアクセント（MMD ステージでの横幅感も把握しやすくする）
    push_mmd_frustum(&mut out, Vec3::new(-2.1, 10.6, 0.7), 0.75, 0.35, 4.2, 10);
    push_mmd_frustum(&mut out, Vec3::new(2.1, 10.6, 0.7), 0.75, 0.35, 4.2, 10);

    out
}

fn push_mmd_box(out: &mut Vec<CityVertex>, center_mmd: Vec3, size: Vec3) {
    let center = CoordinateConverter::mmd_point_to_lucid(center_mmd);
    let h = size * 0.5;
    let faces: [([Vec3; 4], Vec3); 6] = [
        (
            [
                Vec3::new(-h.x, -h.y, h.z),
                Vec3::new(h.x, -h.y, h.z),
                Vec3::new(h.x, h.y, h.z),
                Vec3::new(-h.x, h.y, h.z),
            ],
            Vec3::Z,
        ),
        (
            [
                Vec3::new(h.x, -h.y, -h.z),
                Vec3::new(-h.x, -h.y, -h.z),
                Vec3::new(-h.x, h.y, -h.z),
                Vec3::new(h.x, h.y, -h.z),
            ],
            -Vec3::Z,
        ),
        (
            [
                Vec3::new(h.x, -h.y, h.z),
                Vec3::new(h.x, -h.y, -h.z),
                Vec3::new(h.x, h.y, -h.z),
                Vec3::new(h.x, h.y, h.z),
            ],
            Vec3::X,
        ),
        (
            [
                Vec3::new(-h.x, -h.y, -h.z),
                Vec3::new(-h.x, -h.y, h.z),
                Vec3::new(-h.x, h.y, h.z),
                Vec3::new(-h.x, h.y, -h.z),
            ],
            -Vec3::X,
        ),
        (
            [
                Vec3::new(-h.x, h.y, h.z),
                Vec3::new(h.x, h.y, h.z),
                Vec3::new(h.x, h.y, -h.z),
                Vec3::new(-h.x, h.y, -h.z),
            ],
            Vec3::Y,
        ),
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
    for (quad, n) in faces {
        let v = quad.map(|p| CityVertex {
            position: (center + p).to_array(),
            normal: n.to_array(),
            uv_meta: [0.0, 0.0, MAT_SILHOUETTE, 0.0],
        });
        out.extend_from_slice(&[v[0], v[1], v[2], v[0], v[2], v[3]]);
    }
}

fn push_mmd_frustum(
    out: &mut Vec<CityVertex>,
    base_center_mmd: Vec3,
    r_bottom: f32,
    r_top: f32,
    height: f32,
    segments: u32,
) {
    let base = CoordinateConverter::mmd_point_to_lucid(base_center_mmd);
    for i in 0..segments {
        let a0 = (i as f32) / (segments as f32) * std::f32::consts::TAU;
        let a1 = ((i + 1) as f32) / (segments as f32) * std::f32::consts::TAU;
        let d0 = Vec3::new(a0.cos(), 0.0, a0.sin());
        let d1 = Vec3::new(a1.cos(), 0.0, a1.sin());
        let b0 = base + d0 * r_bottom;
        let b1 = base + d1 * r_bottom;
        let t0 = base + Vec3::Y * height + d0 * r_top;
        let t1 = base + Vec3::Y * height + d1 * r_top;
        let mk = |p: Vec3, n: Vec3| CityVertex {
            position: p.to_array(),
            normal: n.to_array(),
            uv_meta: [0.0, 0.0, MAT_SILHOUETTE, 0.0],
        };
        out.extend_from_slice(&[
            mk(b0, d0),
            mk(b1, d1),
            mk(t1, d1),
            mk(b0, d0),
            mk(t1, d1),
            mk(t0, d0),
        ]);
    }
}

fn push_mmd_sphere(
    out: &mut Vec<CityVertex>,
    center_mmd: Vec3,
    radius: f32,
    segments: u32,
    rings: u32,
) {
    let center = CoordinateConverter::mmd_point_to_lucid(center_mmd);
    let vert = |r: u32, s: u32| -> CityVertex {
        let phi = (r as f32) / (rings as f32) * std::f32::consts::PI;
        let theta = (s as f32) / (segments as f32) * std::f32::consts::TAU;
        let n = Vec3::new(phi.sin() * theta.cos(), phi.cos(), phi.sin() * theta.sin());
        CityVertex {
            position: (center + n * radius).to_array(),
            normal: n.to_array(),
            uv_meta: [0.0, 0.0, MAT_SILHOUETTE, 0.0],
        }
    };
    for r in 0..rings {
        for s in 0..segments {
            let v00 = vert(r, s);
            let v10 = vert(r + 1, s);
            let v11 = vert(r + 1, s + 1);
            let v01 = vert(r, s + 1);
            out.extend_from_slice(&[v00, v10, v11, v00, v11, v01]);
        }
    }
}
