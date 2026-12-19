//! SCAN CITY 系譜の 3D 都市背景プロシージャル生成（`sui-sfc/Lucid` 継承）。
//!
//! すべての建築物・街路・線路・粒子・移動エージェントは MMD 座標系で生成し、
//! `CoordinateConverter::mmd_point_to_lucid` / `mmd_dir_to_lucid` を通じて
//! Lucid 右手系へ変換する（P0 カメラ互換性を 100% 保証）。

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use camera_engine::{CoordinateConverter, EvaluatedCamera, project_world_to_screen};
use glam::Vec3;

/// MMD ワールドスケールでの都市半幅 (`[-168, +168]`)。
pub const CITY_WORLD_EXTENT: f32 = 168.0;
/// 中央ステージ広場のクリア半径（MMD 単位）。ビルや線路を置かず前景モデルの空間を確保する。
pub const STAGE_CLEAR_RADIUS: f32 = 24.5;
/// モデルが立つ高台の半径（MMD 単位）。高台の上面は y = 0 のまま（モデル・カメラ VMD の座標を変えない）。
pub const PLATEAU_RADIUS: f32 = 27.0;
/// 高台から見下ろす街の地面の深さ。街全体をこの分だけ下げる。
pub const CITY_DROP: f32 = 14.0;
/// モデル正面（MMD の -Z 側）でビルを低くする範囲の半径。カメラの前にビルが立たないようにする。
pub const FRONT_LOW_RADIUS: f32 = 110.0;
/// 正面側に置くビルの最大高さ（高台の縁より低い = 見下ろす街並み）。
pub const FRONT_LOW_MAX_HEIGHT: f32 = CITY_DROP - 3.0;

/// モデル正面の扇形（MMD の -Z 方向、左右約 ±55°）に入るか。
pub fn in_front_sector(x: f32, z: f32) -> bool {
    z < 6.0 && x.abs() < (-z + 6.0) * 1.45
}

/// 静的パーティクル（壁面・屋上・路面）の上限数。
const MAX_STATIC_POINTS: usize = 18_000;
/// 通りを行き来する歩行者・車のエージェント数。
const AGENT_COUNT: usize = 600;

pub const MAT_BUILDING: f32 = 0.0;
pub const MAT_STAGE_FLOOR: f32 = 2.0;
pub const MAT_SILHOUETTE: f32 = 3.0;

pub const SEG_KIND_OUTLINE: f32 = 0.0;
pub const SEG_KIND_FLOOR: f32 = 1.0;
pub const SEG_KIND_STREET: f32 = 2.0;
pub const SEG_KIND_RAIL: f32 = 3.0;
pub const SEG_KIND_GRID: f32 = 4.0;
pub const SEG_KIND_TRAIN: f32 = 5.0;
pub const SEG_KIND_STAGE_RING: f32 = 6.0;

pub const POINT_KIND_WALL: f32 = 0.0;
pub const POINT_KIND_ROOF: f32 = 1.0;
pub const POINT_KIND_PEDESTRIAN: f32 = 2.0;
pub const POINT_KIND_CAR: f32 = 3.0;
pub const POINT_KIND_STREET: f32 = 4.0;

/// 面およびシルエット用の共通頂点形式。
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct CityVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    /// ビル面: `[top_y, rand01, mat_kind, accent_tint]`
    /// 床面: `[mmd_x, mmd_z, mat_kind, 0.0]`
    /// シルエット: `[0.0, 0.0, 3.0, 0.0]`
    pub uv_meta: [f32; 4],
}

/// インスタンス線分 1 本（`sui-sfc/Lucid` の `CitySeg` 継承）。
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct CitySeg {
    /// `[ax, ay, az, layer]`（Lucid 右手系座標）
    pub a: [f32; 4],
    /// `[bx, by, bz, kind]`（`0` 稜線 / `1` 階線 / `2` 道路 / `3` 線路 / `4` 格子 / `5` 電車 / `6` ステージリング）
    pub b: [f32; 4],
    /// `[building_top_y, spec_band (0..2), accent_tint (0 or 1), seed]`
    pub c: [f32; 4],
}

/// インスタンス発光点 1 つ（`sui-sfc/Lucid` の `CityPoint` 継承）。
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct CityPoint {
    /// `[x, y, z, kind]`（`0` 壁面 / `1` 屋上 / `2` 人 / `3` 車 / `4` 路面、Lucid 右手系）
    pub p: [f32; 4],
    /// 静的粒子: `[nx, nz, rand01, building_top_y]`
    /// 移動エージェント: `[end_x, end_z, speed, phase]`（Lucid 右手系 XZ）
    pub v: [f32; 4],
}

/// 歌詞を投影できる 3D ビル側面パネル（Lucid 右手系座標）。
#[derive(Debug, Clone, Copy)]
pub struct LyricFacade {
    pub building_id: u32,
    pub center: Vec3,
    pub normal: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    pub width: f32,
    pub height: f32,
}

/// プロシージャル生成された SCAN CITY ジオメトリ。
pub struct ScanCityGeometry {
    pub seed: u32,
    pub face_vertices: Vec<CityVertex>,
    pub segs: Vec<CitySeg>,
    pub points: Vec<CityPoint>,
    pub lyric_facades: Vec<LyricFacade>,
    pub rails: [[f32; 4]; 2],
}

#[derive(Clone, Copy)]
struct Street {
    a: [f32; 2],
    b: [f32; 2],
    width: f32,
}

#[derive(Clone, Copy)]
struct BldBox {
    x0: f32,
    x1: f32,
    z0: f32,
    z1: f32,
    y0: f32,
    y1: f32,
    id: u32,
}

struct Rng(u32);

impl Rng {
    fn next(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x.max(1);
        (x & 0x00FF_FFFF) as f32 / 16_777_216.0
    }

    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next()
    }
}

impl ScanCityGeometry {
    /// `sui-sfc/Lucid` の街区・大通り・複線線路・高層クラスター・ビル群・点群を
    /// MMD ワールドスケールで決定的に生成する。
    pub fn build(seed: u32) -> Self {
        let mut rng = Rng(hash_u32(seed) | 1);
        let mut face_vertices = Vec::with_capacity(28_000);
        let mut segs = Vec::with_capacity(56_000);
        let mut points = Vec::with_capacity(MAX_STATIC_POINTS + AGENT_COUNT);
        let mut lyric_facades = Vec::new();
        let mut streets = Vec::new();

        // 1. 高台（ステージ床・接地リング・崖）。これ以降に作るものは街として CITY_DROP だけ下げる
        build_stage_floor_and_rings(&mut face_vertices, &mut segs);
        let (city_face_start, city_seg_start) = (face_vertices.len(), segs.len());

        // 2. 不規則な街路格子（X=0 / Z=0 付近を中央キャニオン大通りとしてスナップ）
        let xs = build_street_axis(&mut rng);
        let zs = build_street_axis(&mut rng);

        let wide_x: Vec<f32> = xs
            .iter()
            .enumerate()
            .map(|(i, &x)| {
                if x.abs() < 0.01 || i % 3 == 1 || rng.next() < 0.25 {
                    5.2
                } else {
                    2.8
                }
            })
            .collect();
        let wide_z: Vec<f32> = zs
            .iter()
            .enumerate()
            .map(|(i, &z)| {
                if z.abs() < 0.01 || i % 3 == 2 || rng.next() < 0.25 {
                    5.2
                } else {
                    2.8
                }
            })
            .collect();

        for (i, &x) in xs.iter().enumerate() {
            if i == 0 || i + 1 == xs.len() {
                continue;
            }
            streets.push(Street {
                a: [x, -CITY_WORLD_EXTENT],
                b: [x, CITY_WORLD_EXTENT],
                width: wide_x[i],
            });
        }
        for (i, &z) in zs.iter().enumerate() {
            if i == 0 || i + 1 == zs.len() {
                continue;
            }
            streets.push(Street {
                a: [-CITY_WORLD_EXTENT, z],
                b: [CITY_WORLD_EXTENT, z],
                width: wide_z[i],
            });
        }

        // 3. 道路（縁石の 2 本線 + 大通り中央破線）および地図の格子
        for st in &streets {
            let (dx, dz) = (st.b[0] - st.a[0], st.b[1] - st.a[1]);
            let l = (dx * dx + dz * dz).sqrt().max(1e-4);
            let (nx, nz) = (-dz / l, dx / l);
            let n = (l / 12.0).ceil() as usize;
            for k in 0..n {
                let u0 = (k as f32) / (n as f32);
                let u1 = ((k + 1) as f32) / (n as f32);
                let p0 = [st.a[0] + dx * u0, st.a[1] + dz * u0];
                let p1 = [st.a[0] + dx * u1, st.a[1] + dz * u1];
                for side in [-1.0_f32, 1.0] {
                    let o = side * st.width * 0.5;
                    push_seg_mmd(
                        &mut segs,
                        [p0[0] + nx * o, 0.04, p0[1] + nz * o],
                        [p1[0] + nx * o, 0.04, p1[1] + nz * o],
                        0.0,
                        SEG_KIND_STREET,
                        [0.0, 0.0, 0.0, 0.5],
                    );
                }
                if st.width > 4.0 && k % 2 == 0 {
                    push_seg_mmd(
                        &mut segs,
                        [p0[0], 0.04, p0[1]],
                        [(p0[0] + p1[0]) * 0.5, 0.04, (p0[1] + p1[1]) * 0.5],
                        0.0,
                        SEG_KIND_STREET,
                        [0.0, 0.0, 0.0, 0.8],
                    );
                }
            }
        }

        for k in 0..=10 {
            let g = -CITY_WORLD_EXTENT + 2.0 * CITY_WORLD_EXTENT * (k as f32) / 10.0;
            push_seg_mmd(
                &mut segs,
                [g, 0.01, -CITY_WORLD_EXTENT],
                [g, 0.01, CITY_WORLD_EXTENT],
                0.0,
                SEG_KIND_GRID,
                [0.0, 0.0, 0.0, 0.25],
            );
            push_seg_mmd(
                &mut segs,
                [-CITY_WORLD_EXTENT, 0.01, g],
                [CITY_WORLD_EXTENT, 0.01, g],
                0.0,
                SEG_KIND_GRID,
                [0.0, 0.0, 0.0, 0.25],
            );
        }

        // 4. 線路 2 本（緩やかな正弦カーブ、複線。中央ステージ外周 |offset| >= 34）
        let rail_freq_a = std::f32::consts::PI / CITY_WORLD_EXTENT;
        let rail_freq_b = 2.0 * std::f32::consts::PI / CITY_WORLD_EXTENT;
        let rails: [[f32; 4]; 2] = [
            [
                if rng.next() < 0.5 {
                    rng.range(-78.0, -44.0)
                } else {
                    rng.range(44.0, 78.0)
                },
                rng.range(5.0, 11.0),
                rail_freq_a,
                rng.range(0.0, std::f32::consts::TAU),
            ],
            [
                if rng.next() < 0.5 {
                    rng.range(-78.0, -44.0)
                } else {
                    rng.range(44.0, 78.0)
                },
                rng.range(5.0, 11.0),
                rail_freq_b,
                rng.range(0.0, std::f32::consts::TAU),
            ],
        ];

        let mut rail_pts: Vec<[f32; 2]> = Vec::new();
        for (ri, rp) in rails.iter().enumerate() {
            let n = 96;
            let mut prev: Option<[f32; 2]> = None;
            for k in 0..=n {
                let s = -CITY_WORLD_EXTENT + 2.0 * CITY_WORLD_EXTENT * (k as f32) / (n as f32);
                let c = rail_curve(ri, s, *rp);
                rail_pts.push(c);
                if let Some(p) = prev {
                    let (dx, dz) = (c[0] - p[0], c[1] - p[1]);
                    let l = (dx * dx + dz * dz).sqrt().max(1e-4);
                    let (nx, nz) = (-dz / l, dx / l);
                    for off in [-1.1_f32, -0.5, 0.5, 1.1] {
                        push_seg_mmd(
                            &mut segs,
                            [p[0] + nx * off, 0.08, p[1] + nz * off],
                            [c[0] + nx * off, 0.08, c[1] + nz * off],
                            0.1,
                            SEG_KIND_RAIL,
                            [0.0, 0.0, 0.0, 0.7],
                        );
                    }
                    if k % 2 == 0 {
                        push_seg_mmd(
                            &mut segs,
                            [c[0] - nx * 1.4, 0.06, c[1] - nz * 1.4],
                            [c[0] + nx * 1.4, 0.06, c[1] + nz * 1.4],
                            0.1,
                            SEG_KIND_RAIL,
                            [0.0, 0.0, 0.0, 0.4],
                        );
                    }
                }
                prev = Some(c);
            }
        }
        let near_rail = |p: [f32; 2], r: f32| {
            rail_pts
                .iter()
                .any(|q| (q[0] - p[0]).abs() < r && (q[1] - p[1]).abs() < r)
        };

        // 5. 高層ビルが密集する 8 つのガウス中心クラスター（中央ステージ外周リング〜遠景地平線）
        let clusters: Vec<([f32; 2], f32, f32)> = (0..8)
            .map(|k| {
                let ang = (k as f32) / 8.0 * std::f32::consts::TAU + rng.range(-0.30, 0.30);
                let rad = rng.range(42.0, 145.0);
                let center = [ang.cos() * rad, ang.sin() * rad];
                let spread = rng.range(22.0, 38.0);
                let weight = rng.range(0.85, 1.45);
                (center, spread, weight)
            })
            .collect();

        let cluster_density = |p: [f32; 2]| -> f32 {
            clusters
                .iter()
                .map(|(c, spread, weight)| {
                    let dx = p[0] - c[0];
                    let dz = p[1] - c[1];
                    weight * (-(dx * dx + dz * dz) / (2.0 * spread * spread)).exp()
                })
                .fold(0.22_f32, f32::max)
                .min(1.65)
        };

        // 6. 街区ごとの区画割り・ビル群・セットバックタワー生成
        let mut blds: Vec<BldBox> = Vec::new();
        let mut id = 0u32;

        for i in 0..(xs.len() - 1) {
            for j in 0..(zs.len() - 1) {
                let bx0 = xs[i] + wide_x[i] * 0.5 + 0.8;
                let bx1 = xs[i + 1] - wide_x[i + 1] * 0.5 - 0.8;
                let bz0 = zs[j] + wide_z[j] * 0.5 + 0.8;
                let bz1 = zs[j + 1] - wide_z[j + 1] * 0.5 - 0.8;
                if bx1 - bx0 < 4.0 || bz1 - bz0 < 4.0 {
                    continue;
                }
                // 約 10% を公園・空き地にして視界の抜けを作る
                if rng.next() < 0.10 {
                    continue;
                }

                let nx = ((bx1 - bx0) / rng.range(6.5, 12.5)).round().max(1.0) as usize;
                let nz = ((bz1 - bz0) / rng.range(6.5, 12.5)).round().max(1.0) as usize;

                for a in 0..nx {
                    for b in 0..nz {
                        let lx0 = bx0 + (bx1 - bx0) * (a as f32) / (nx as f32);
                        let lx1 = bx0 + (bx1 - bx0) * ((a + 1) as f32) / (nx as f32);
                        let lz0 = bz0 + (bz1 - bz0) * (b as f32) / (nz as f32);
                        let lz1 = bz0 + (bz1 - bz0) * ((b + 1) as f32) / (nz as f32);
                        let ins = rng.range(0.35, 1.0);
                        let (x0, x1, z0, z1) = (lx0 + ins, lx1 - ins, lz0 + ins, lz1 - ins);
                        if x1 - x0 < 2.4 || z1 - z0 < 2.4 {
                            continue;
                        }

                        // 中央ステージ広場（原点からの距離 < STAGE_CLEAR_RADIUS）と重なる区画は除外
                        let closest_x = 0.0_f32.clamp(x0, x1);
                        let closest_z = 0.0_f32.clamp(z0, z1);
                        if (closest_x * closest_x + closest_z * closest_z).sqrt()
                            < PLATEAU_RADIUS + 2.0
                        {
                            continue;
                        }

                        let center = [(x0 + x1) * 0.5, (z0 + z1) * 0.5];
                        if near_rail(center, 4.2) {
                            continue;
                        }

                        let d = cluster_density(center);
                        let r = rng.next();
                        let mut h = 4.0
                            + 4.5 * rng.next()
                            + d * 68.0 * r.powf(1.6)
                            + if r > 0.98 { 22.0 } else { 0.0 };
                        // 遠景の超高層感を保ちつつ極端な切れ目を防ぐ
                        let radial = (center[0] * center[0] + center[1] * center[1]).sqrt();
                        if radial > 148.0 {
                            h *= 0.72;
                        }
                        h = h.clamp(4.0, 110.0);
                        // モデルの正面側は低いビルだけ（高台から見下ろす街並み、カメラの前を塞がない）
                        if radial < FRONT_LOW_RADIUS && in_front_sector(center[0], center[1]) {
                            if radial < STAGE_CLEAR_RADIUS + 20.0 {
                                continue;
                            }
                            h = h.min(FRONT_LOW_MAX_HEIGHT * rng.range(0.45, 1.0));
                        }

                        blds.push(BldBox {
                            x0,
                            x1,
                            z0,
                            z1,
                            y0: 0.0,
                            y1: h,
                            id,
                        });

                        // 高い建物は上に段差セットバック棟や尖塔を載せる
                        if h > 22.0 && rng.next() < 0.55 {
                            let scale = rng.range(0.45, 0.72);
                            let inset_x = (x1 - x0) * (1.0 - scale) * 0.5;
                            let inset_z = (z1 - z0) * (1.0 - scale) * 0.5;
                            let h2 = h + h * rng.range(0.14, 0.42);
                            blds.push(BldBox {
                                x0: x0 + inset_x,
                                x1: x1 - inset_x,
                                z0: z0 + inset_z,
                                z1: z1 - inset_z,
                                y0: h,
                                y1: h2.min(120.0),
                                id,
                            });
                            if h > 50.0 && rng.next() < 0.45 {
                                let spire_ix = (x1 - x0) * 0.375;
                                let spire_iz = (z1 - z0) * 0.375;
                                let h3 = h2 + rng.range(8.0, 18.0);
                                blds.push(BldBox {
                                    x0: x0 + spire_ix,
                                    x1: x1 - spire_ix,
                                    z0: z0 + spire_iz,
                                    z1: z1 - spire_iz,
                                    y0: h2.min(120.0),
                                    y1: h3.min(128.0),
                                    id,
                                });
                            }
                        }

                        id += 1;
                    }
                }
            }
        }

        // 各ビルの最高高さとスペアナ帯域・アクセント色を決定
        let mut top_of: HashMap<u32, f32> = HashMap::with_capacity(id as usize);
        for b in &blds {
            let e = top_of.entry(b.id).or_insert(0.0);
            *e = e.max(b.y1);
        }
        let mut tops: Vec<f32> = top_of.values().copied().collect();
        tops.sort_by(f32::total_cmp);

        let building_meta = |bid: u32| -> (f32, f32, f32, f32) {
            let top = top_of.get(&bid).copied().unwrap_or(10.0);
            let q = tops.partition_point(|&x| x < top) as f32 / (tops.len().max(1) as f32);
            let spec_band = (q * 2.0).clamp(0.0, 2.0);
            let accent_tint = if hash01(bid, 17) < 0.28 { 1.0 } else { 0.0 };
            let b_seed = hash01(bid, 7);
            (top, spec_band, accent_tint, b_seed)
        };

        // 7. 建物の黒塗り遮蔽面・稜線・階層リング・歌詞パネル登録
        let floor_step = 2.4_f32;
        for bd in &blds {
            let (top_y, spec_band, accent_tint, b_seed) = building_meta(bd.id);
            let meta_c = [top_y, spec_band, accent_tint, b_seed];
            let (x0, x1, z0, z1, y0, y1) = (bd.x0, bd.x1, bd.z0, bd.z1, bd.y0, bd.y1);

            // 遮蔽用ポリゴン面（5面: 4側面 + 屋上）
            push_occluder_box(&mut face_vertices, *bd, top_y, b_seed, accent_tint);

            // 建物の稜線 (垂直 4 本 + 上端 4 本 + 接地時のみ下端 4 本)
            let corners = [[x0, z0], [x1, z0], [x1, z1], [x0, z1]];
            for k in 0..4 {
                let p = corners[k];
                let q = corners[(k + 1) % 4];
                if y0 <= 0.01 {
                    push_seg_mmd(
                        &mut segs,
                        [p[0], y0, p[1]],
                        [q[0], y0, q[1]],
                        0.0,
                        SEG_KIND_OUTLINE,
                        meta_c,
                    );
                }
                push_seg_mmd(
                    &mut segs,
                    [p[0], y1, p[1]],
                    [q[0], y1, q[1]],
                    0.5,
                    SEG_KIND_OUTLINE,
                    meta_c,
                );
                push_seg_mmd(
                    &mut segs,
                    [p[0], y0, p[1]],
                    [p[0], y1, p[1]],
                    0.0,
                    SEG_KIND_OUTLINE,
                    meta_c,
                );
            }

            // 水平の階層ワイヤーフレーム（2.4 MMD 単位ごと、最大 18 層）
            let h = y1 - y0;
            let n_floor = ((h / floor_step).floor() as usize).min(18);
            if n_floor >= 2 {
                let step = h / (n_floor as f32);
                for f in 1..n_floor {
                    let fy = y0 + step * (f as f32);
                    for k in 0..4 {
                        let p = corners[k];
                        let q = corners[(k + 1) % 4];
                        push_seg_mmd(
                            &mut segs,
                            [p[0], fy, p[1]],
                            [q[0], fy, q[1]],
                            0.2,
                            SEG_KIND_FLOOR,
                            meta_c,
                        );
                    }
                }
            }

            // 歌詞投影用ビル側面登録（ステージ外周〜中景の地上棟かつ高さ >= 24）
            if y0 <= 0.01 && h >= 24.0 {
                let cx = (x0 + x1) * 0.5;
                let cz = (z0 + z1) * 0.5;
                let dist = (cx * cx + cz * cz).sqrt();
                if (26.0..=88.0).contains(&dist) {
                    register_building_facades(
                        &mut lyric_facades,
                        bd.id,
                        Vec3::new(cx, 0.0, cz),
                        x1 - x0,
                        z1 - z0,
                        h,
                    );
                }
            }
        }

        // 8. 壁面・屋上・路面の光の粒（総面積から間隔を決定し MAX_STATIC_POINTS に収める）
        let wall_roof_area: f32 = blds
            .iter()
            .map(|b| {
                2.0 * ((b.x1 - b.x0) + (b.z1 - b.z0)) * (b.y1 - b.y0)
                    + (b.x1 - b.x0) * (b.z1 - b.z0)
            })
            .sum();
        let street_area: f32 = streets
            .iter()
            .map(|s| ((s.b[0] - s.a[0]).powi(2) + (s.b[1] - s.a[1]).powi(2)).sqrt() * s.width)
            .sum();
        let sp = ((wall_roof_area + street_area) / ((MAX_STATIC_POINTS as f32) * 0.90))
            .sqrt()
            .max(0.85);

        for bd in &blds {
            let (top_y, _, _, _) = building_meta(bd.id);
            let faces4 = [
                ([bd.x0, bd.z0], [bd.x1, bd.z0], [0.0_f32, -1.0_f32]),
                ([bd.x1, bd.z0], [bd.x1, bd.z1], [1.0, 0.0]),
                ([bd.x1, bd.z1], [bd.x0, bd.z1], [0.0, 1.0]),
                ([bd.x0, bd.z1], [bd.x0, bd.z0], [-1.0, 0.0]),
            ];
            let h = bd.y1 - bd.y0;
            for (a, b, n) in faces4 {
                let w = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
                let nc = (w / sp).ceil() as usize;
                let nr = (h / sp).ceil() as usize;
                for ci in 0..nc {
                    for ri in 0..nr {
                        if points.len() >= MAX_STATIC_POINTS {
                            break;
                        }
                        let u = (ci as f32 + rng.range(0.2, 0.8)) / (nc.max(1) as f32);
                        let y = bd.y0 + (ri as f32 + rng.range(0.2, 0.8)) / (nr.max(1) as f32) * h;
                        let x = a[0] + (b[0] - a[0]) * u + n[0] * 0.06;
                        let z = a[1] + (b[1] - a[1]) * u + n[1] * 0.06;
                        let pos_l = CoordinateConverter::mmd_point_to_lucid(Vec3::new(x, y, z));
                        let n_l = CoordinateConverter::mmd_dir_to_lucid(Vec3::new(n[0], 0.0, n[1]));
                        points.push(CityPoint {
                            p: [pos_l.x, pos_l.y, pos_l.z, POINT_KIND_WALL],
                            v: [n_l.x, n_l.z, rng.next(), top_y],
                        });
                    }
                }
            }

            let nc = ((bd.x1 - bd.x0) / sp).ceil() as usize;
            let nr = ((bd.z1 - bd.z0) / sp).ceil() as usize;
            for ci in 0..nc {
                for ri in 0..nr {
                    if points.len() >= MAX_STATIC_POINTS {
                        break;
                    }
                    let x = bd.x0
                        + (ci as f32 + rng.range(0.2, 0.8)) / (nc.max(1) as f32) * (bd.x1 - bd.x0);
                    let z = bd.z0
                        + (ri as f32 + rng.range(0.2, 0.8)) / (nr.max(1) as f32) * (bd.z1 - bd.z0);
                    let pos_l =
                        CoordinateConverter::mmd_point_to_lucid(Vec3::new(x, bd.y1 + 0.05, z));
                    points.push(CityPoint {
                        p: [pos_l.x, pos_l.y, pos_l.z, POINT_KIND_ROOF],
                        v: [0.0, 0.0, rng.next(), top_y],
                    });
                }
            }
        }

        // 路面の光粒（ステージ広場外のみ）
        for st in &streets {
            let (dx, dz) = (st.b[0] - st.a[0], st.b[1] - st.a[1]);
            let l = (dx * dx + dz * dz).sqrt().max(1e-4);
            let (nx, nz) = (-dz / l, dx / l);
            let n = (l * st.width / (sp * sp)) as usize;
            for _ in 0..n {
                if points.len() >= MAX_STATIC_POINTS {
                    break;
                }
                let u = rng.next();
                let o = (rng.next() - 0.5) * st.width;
                let x = st.a[0] + dx * u + nx * o;
                let z = st.a[1] + dz * u + nz * o;
                if (x * x + z * z).sqrt() < STAGE_CLEAR_RADIUS - 1.5 {
                    continue;
                }
                let pos_l = CoordinateConverter::mmd_point_to_lucid(Vec3::new(x, 0.06, z));
                points.push(CityPoint {
                    p: [pos_l.x, pos_l.y, pos_l.z, POINT_KIND_STREET],
                    v: [0.0, 0.0, rng.next(), 0.0],
                });
            }
        }

        // 9. 通りを行き来する歩行者・車（中央ステージ広場外の通り区間に配置）
        if !streets.is_empty() {
            let mut placed = 0usize;
            let mut attempts = 0usize;
            while placed < AGENT_COUNT && attempts < AGENT_COUNT * 8 {
                attempts += 1;
                let st = streets[((rng.next() * streets.len() as f32) as usize) % streets.len()];
                let is_car = rng.next() < 0.42;
                let (dx, dz) = (st.b[0] - st.a[0], st.b[1] - st.a[1]);
                let l = (dx * dx + dz * dz).sqrt().max(1e-4);
                let (nx, nz) = (-dz / l, dx / l);
                let offset = if is_car {
                    (rng.next() - 0.5) * st.width * 0.65
                } else {
                    (if rng.next() < 0.5 { -0.5 } else { 0.5 })
                        * st.width
                        * rng.range(0.85, 1.15)
                };
                let u0 = rng.next();
                let span = rng.range(0.08, 0.30);
                let u1 = (u0 + span * if rng.next() < 0.5 { -1.0 } else { 1.0 }).clamp(0.0, 1.0);
                let a = [st.a[0] + dx * u0 + nx * offset, st.a[1] + dz * u0 + nz * offset];
                let b = [st.a[0] + dx * u1 + nx * offset, st.a[1] + dz * u1 + nz * offset];

                // 経路の中点・両端が中央ステージ広場に入らないよう除外
                let mid = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
                if (a[0] * a[0] + a[1] * a[1]).sqrt() < STAGE_CLEAR_RADIUS
                    || (b[0] * b[0] + b[1] * b[1]).sqrt() < STAGE_CLEAR_RADIUS
                    || (mid[0] * mid[0] + mid[1] * mid[1]).sqrt() < STAGE_CLEAR_RADIUS
                {
                    continue;
                }

                let len = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2))
                    .sqrt()
                    .max(1.0);
                let speed = if is_car {
                    rng.range(4.5, 9.5)
                } else {
                    rng.range(0.5, 1.2)
                } / len;

                let a_l = CoordinateConverter::mmd_point_to_lucid(Vec3::new(a[0], 0.22, a[1]));
                let b_l = CoordinateConverter::mmd_point_to_lucid(Vec3::new(b[0], 0.22, b[1]));

                points.push(CityPoint {
                    p: [
                        a_l.x,
                        a_l.y,
                        a_l.z,
                        if is_car {
                            POINT_KIND_CAR
                        } else {
                            POINT_KIND_PEDESTRIAN
                        },
                    ],
                    v: [b_l.x, b_l.z, speed, rng.next()],
                });
                placed += 1;
            }
        }

        // 街全体を高台の下へ下げる（高台の上面がその下を隠す）
        let drop_l = CoordinateConverter::mmd_point_to_lucid(Vec3::new(0.0, -CITY_DROP, 0.0)).y;
        for v in &mut face_vertices[city_face_start..] {
            v.position[1] += drop_l;
            if v.uv_meta[2] < 0.5 {
                v.uv_meta[0] -= CITY_DROP;
            }
        }
        for sg in &mut segs[city_seg_start..] {
            sg.a[1] += drop_l;
            sg.b[1] += drop_l;
            sg.c[0] -= CITY_DROP;
        }
        for pt in &mut points {
            pt.p[1] += drop_l;
            if pt.p[3] < 1.5 {
                pt.v[3] -= CITY_DROP;
            }
        }
        for f in &mut lyric_facades {
            f.center.y += drop_l;
        }

        Self {
            seed,
            face_vertices,
            segs,
            points,
            lyric_facades,
            rails,
        }
    }

    /// 指定時刻 `t`（秒）に複線線路を走る 7 両編成ワイヤーフレーム電車の線分を `out` に詰める。
    pub fn train_segs_into(&self, t: f64, out: &mut Vec<CitySeg>) {
        const PERIOD: f64 = 18.0;
        const RUN: f64 = 12.0;
        const SPEED: f32 = 24.0;
        const CARS: usize = 7;
        const CAR_LEN: f32 = 7.2;
        const GAP: f32 = 1.0;
        out.clear();
        if t < 0.0 {
            return;
        }
        let k = (t / PERIOD).floor() as u32;
        let start =
            (k as f64) * PERIOD + f64::from(hash01(self.seed ^ 0x7A1A, k)) * (PERIOD - RUN) * 0.4;
        let age = t - start;
        if !(0.0..RUN).contains(&age) {
            return;
        }
        let ri = (k as usize + self.seed as usize) % 2;
        let rp = self.rails[ri];
        let dir = if hash01(self.seed ^ 0x51DE, k) < 0.5 {
            1.0
        } else {
            -1.0
        };
        let s0 = (hash01(self.seed ^ 0xC0DE, k) - 0.5) * 1.4 * CITY_WORLD_EXTENT;
        let head = s0 + dir * SPEED * (age as f32);

        let (hw, y0, y1) = (1.24_f32, 0.24 - CITY_DROP, 2.50 - CITY_DROP);
        for car in 0..CARS {
            let sa = head - dir * (car as f32 * (CAR_LEN + GAP));
            let sb = sa - dir * CAR_LEN;
            let a = rail_curve(ri, sa, rp);
            let b = rail_curve(ri, sb, rp);
            let (dx, dz) = (a[0] - b[0], a[1] - b[1]);
            let l = (dx * dx + dz * dz).sqrt().max(1e-4);
            let (nx, nz) = (-dz / l * hw, dx / l * hw);
            let corner = |p: [f32; 2], side: f32, y: f32| [p[0] + nx * side, y, p[1] + nz * side];
            let mut edge = |p: [f32; 3], q: [f32; 3]| {
                push_seg_mmd(
                    out,
                    p,
                    q,
                    0.1,
                    SEG_KIND_TRAIN,
                    [y1 + CITY_DROP, 1.0, 0.0, 0.9],
                );
            };

            for y in [y0, y1] {
                for side in [-1.0_f32, 1.0] {
                    edge(corner(a, side, y), corner(b, side, y));
                }
                edge(corner(a, -1.0, y), corner(a, 1.0, y));
                edge(corner(b, -1.0, y), corner(b, 1.0, y));
            }
            for side in [-1.0_f32, 1.0] {
                edge(corner(a, side, y0), corner(a, side, y1));
                edge(corner(b, side, y0), corner(b, side, y1));
                let ym = y0 + (y1 - y0) * 0.62;
                edge(corner(a, side, ym), corner(b, side, ym));
            }
        }
    }
}

/// カメラ正面寄りで、かつ中央セーフゾーンを避けた最適な歌詞表示用ビル側面を選ぶ。
pub fn select_lyric_facade(
    facades: &[LyricFacade],
    camera: &EvaluatedCamera,
    width: u32,
    height: u32,
) -> LyricFacade {
    let w = width.max(1) as f32;
    let h = height.max(1) as f32;
    let cam_pos = camera.state.camera_position;
    let cam_fwd = camera.state.forward.normalize();

    let mut best: Option<(f32, LyricFacade)> = None;

    for &f in facades {
        let to_facade = f.center - cam_pos;
        let dist = to_facade.length();
        if dist < 24.0 || dist > 135.0 {
            continue;
        }
        let dir = to_facade / dist;
        let view_align = dir.dot(cam_fwd);
        if view_align < 0.60 {
            continue;
        }
        let facing = f.normal.dot(-dir);
        if facing < 0.54 {
            continue;
        }

        let Some(sp) = project_world_to_screen(camera.view_proj, f.center, width, height) else {
            continue;
        };
        let sx = sp.x / w;
        let sy = sp.y / h;

        if !(0.14..=0.86).contains(&sx) || !(0.10..=0.64).contains(&sy) {
            continue;
        }

        // 中央セーフゾーン（モデルが立つ中央下部: x ∈ [0.33, 0.67], y >= 0.34）は絶対に避ける
        let in_center_safe_zone = (0.33..=0.67).contains(&sx) && sy >= 0.34;
        if in_center_safe_zone {
            continue;
        }

        let near_bonus = 1.0 - ((dist - 38.0).max(0.0) / 95.0).clamp(0.0, 1.0);
        let upper_bonus = if sy < 0.36 { 0.45 } else { 0.15 };
        let width_bonus = (f.width / 14.0).clamp(0.4, 1.2);
        let score =
            near_bonus * 2.4 + facing * 2.2 + view_align * 1.2 + upper_bonus + width_bonus * 0.4;

        if best.map(|(s, _)| score > s).unwrap_or(true) {
            best = Some((score, f));
        }
    }

    if let Some((_, chosen)) = best {
        return chosen;
    }

    let right = camera.state.right.normalize();
    let up = camera.state.up.normalize();
    let center = cam_pos + cam_fwd * 58.0 + up * 13.5 + right * 11.5;
    LyricFacade {
        building_id: u32::MAX,
        center,
        normal: -cam_fwd,
        right,
        up,
        width: 20.0,
        height: 5.5,
    }
}

fn build_street_axis(rng: &mut Rng) -> Vec<f32> {
    let mut v = vec![-CITY_WORLD_EXTENT];
    let mut x = -CITY_WORLD_EXTENT;
    loop {
        x += rng.range(16.5, 28.0);
        if x > CITY_WORLD_EXTENT - 10.0 {
            break;
        }
        v.push(x);
    }
    v.push(CITY_WORLD_EXTENT);

    // 原点 (0.0) に最も近い通り（[-10, 10] 以内）を 0.0 へスナップして中央キャニオン大通りを通す
    let mut best_idx: Option<usize> = None;
    let mut best_abs = 10.0_f32;
    for (idx, &coord) in v.iter().enumerate().skip(1).take(v.len().saturating_sub(2)) {
        let a = coord.abs();
        if a <= best_abs {
            best_abs = a;
            best_idx = Some(idx);
        }
    }
    if let Some(idx) = best_idx {
        v[idx] = 0.0;
    } else if let Some(pos) = v.windows(2).position(|w| w[0] < -6.5 && w[1] > 6.5) {
        v.insert(pos + 1, 0.0);
    }
    v
}

fn rail_curve(ri: usize, s: f32, rp: [f32; 4]) -> [f32; 2] {
    let lateral = rp[0] + rp[1] * (rp[2] * s + rp[3]).sin();
    if ri == 0 {
        [s, lateral]
    } else {
        [lateral, s]
    }
}

fn build_stage_floor_and_rings(faces: &mut Vec<CityVertex>, segs: &mut Vec<CitySeg>) {
    let floor_v = |p: Vec3| CityVertex {
        position: CoordinateConverter::mmd_point_to_lucid(p).to_array(),
        normal: [0.0, 1.0, 0.0],
        uv_meta: [p.x, p.z, MAT_STAGE_FLOOR, 0.0],
    };
    // 街の地面（高台の下）
    let ext = 340.0_f32;
    let y = -CITY_DROP;
    let v = [
        Vec3::new(-ext, y, -ext),
        Vec3::new(ext, y, -ext),
        Vec3::new(ext, y, ext),
        Vec3::new(-ext, y, ext),
    ]
    .map(floor_v);
    faces.extend_from_slice(&[v[0], v[1], v[2], v[0], v[2], v[3]]);

    // 高台の上面（円盤）と崖
    let steps = 96u32;
    let r = PLATEAU_RADIUS;
    let rim = |i: u32, y: f32| {
        let a = (i % steps) as f32 / steps as f32 * std::f32::consts::TAU;
        Vec3::new(a.cos() * r, y, a.sin() * r)
    };
    for i in 0..steps {
        faces.extend_from_slice(&[
            floor_v(Vec3::ZERO),
            floor_v(rim(i, 0.0)),
            floor_v(rim(i + 1, 0.0)),
        ]);
        let (p0, p1) = (rim(i, 0.0), rim(i + 1, 0.0));
        let n = CoordinateConverter::mmd_dir_to_lucid(((p0 + p1) * 0.5).normalize()).to_array();
        let wall = |p: Vec3| CityVertex {
            position: CoordinateConverter::mmd_point_to_lucid(p).to_array(),
            normal: n,
            uv_meta: [0.0, 0.5, MAT_BUILDING, 0.0],
        };
        let (q0, q1) = (rim(i, -CITY_DROP), rim(i + 1, -CITY_DROP));
        faces.extend_from_slice(&[wall(p0), wall(p1), wall(q1), wall(p0), wall(q1), wall(q0)]);
        // 高台の縁の発光ライン
        push_seg_mmd(
            segs,
            [p0.x, 0.04, p0.z],
            [p1.x, 0.04, p1.z],
            0.0,
            SEG_KIND_STAGE_RING,
            [0.0, 0.0, 0.0, 0.85],
        );
    }

    // 中央ステージ接地リング（4.5, 9.5, 16.0, 23.0）
    let radii = [4.5_f32, 9.5, 16.0, 23.0];
    for (ri, &rad) in radii.iter().enumerate() {
        let ring_seed = 0.25 + (ri as f32) * 0.2;
        let accent = if ri == 0 { 1.0 } else { 0.0 };
        for i in 0..steps {
            let a0 = (i as f32) / (steps as f32) * std::f32::consts::TAU;
            let a1 = ((i + 1) as f32) / (steps as f32) * std::f32::consts::TAU;
            push_seg_mmd(
                segs,
                [a0.cos() * rad, 0.04, a0.sin() * rad],
                [a1.cos() * rad, 0.04, a1.sin() * rad],
                0.0,
                SEG_KIND_STAGE_RING,
                [0.0, 0.0, accent, ring_seed],
            );
        }
    }
}

fn push_occluder_box(
    out: &mut Vec<CityVertex>,
    bd: BldBox,
    top_y: f32,
    b_seed: f32,
    accent_tint: f32,
) {
    let (x0, x1, z0, z1, y0, y1) = (bd.x0, bd.x1, bd.z0, bd.z1, bd.y0, bd.y1);
    let quads: [([Vec3; 4], Vec3); 5] = [
        (
            [
                Vec3::new(x0, y0, z0),
                Vec3::new(x1, y0, z0),
                Vec3::new(x1, y1, z0),
                Vec3::new(x0, y1, z0),
            ],
            -Vec3::Z,
        ),
        (
            [
                Vec3::new(x1, y0, z0),
                Vec3::new(x1, y0, z1),
                Vec3::new(x1, y1, z1),
                Vec3::new(x1, y1, z0),
            ],
            Vec3::X,
        ),
        (
            [
                Vec3::new(x1, y0, z1),
                Vec3::new(x0, y0, z1),
                Vec3::new(x0, y1, z1),
                Vec3::new(x1, y1, z1),
            ],
            Vec3::Z,
        ),
        (
            [
                Vec3::new(x0, y0, z1),
                Vec3::new(x0, y0, z0),
                Vec3::new(x0, y1, z0),
                Vec3::new(x0, y1, z1),
            ],
            -Vec3::X,
        ),
        (
            [
                Vec3::new(x0, y1, z0),
                Vec3::new(x1, y1, z0),
                Vec3::new(x1, y1, z1),
                Vec3::new(x0, y1, z1),
            ],
            Vec3::Y,
        ),
    ];

    for (pts, n_mmd) in quads {
        let n_l = CoordinateConverter::mmd_dir_to_lucid(n_mmd).to_array();
        let verts = pts.map(|p| CityVertex {
            position: CoordinateConverter::mmd_point_to_lucid(p).to_array(),
            normal: n_l,
            uv_meta: [top_y, b_seed, MAT_BUILDING, accent_tint],
        });
        out.extend_from_slice(&[
            verts[0], verts[1], verts[2], verts[0], verts[2], verts[3],
        ]);
    }
}

fn push_seg_mmd(
    segs: &mut Vec<CitySeg>,
    a_mmd: [f32; 3],
    b_mmd: [f32; 3],
    layer: f32,
    kind: f32,
    c: [f32; 4],
) {
    let a = CoordinateConverter::mmd_point_to_lucid(Vec3::from_array(a_mmd));
    let b = CoordinateConverter::mmd_point_to_lucid(Vec3::from_array(b_mmd));
    segs.push(CitySeg {
        a: [a.x, a.y, a.z, layer],
        b: [b.x, b.y, b.z, kind],
        c,
    });
}

fn register_building_facades(
    facades: &mut Vec<LyricFacade>,
    building_id: u32,
    base_mmd: Vec3,
    w: f32,
    d: f32,
    h: f32,
) {
    let panel_y = (h * 0.42).clamp(16.0, 32.0).min(h - 5.0);
    let panel_h = (w.min(d) * 0.48).clamp(4.8, 7.0);
    let hw = w * 0.5;
    let hd = d * 0.5;
    let eps = 0.28_f32;

    let defs = [
        (
            Vec3::new(base_mmd.x, panel_y, base_mmd.z - hd - eps),
            -Vec3::Z,
            (w * 1.45).clamp(15.0, 21.0),
        ),
        (
            Vec3::new(base_mmd.x, panel_y, base_mmd.z + hd + eps),
            Vec3::Z,
            (w * 1.45).clamp(15.0, 21.0),
        ),
        (
            Vec3::new(base_mmd.x - hw - eps, panel_y, base_mmd.z),
            -Vec3::X,
            (d * 1.45).clamp(15.0, 21.0),
        ),
        (
            Vec3::new(base_mmd.x + hw + eps, panel_y, base_mmd.z),
            Vec3::X,
            (d * 1.45).clamp(15.0, 21.0),
        ),
    ];

    let to_origin = Vec3::new(-base_mmd.x, 0.0, -base_mmd.z).normalize_or_zero();
    for (center_mmd, normal_mmd, face_w) in defs {
        if normal_mmd.dot(to_origin) < -0.05 {
            continue;
        }
        let center = CoordinateConverter::mmd_point_to_lucid(center_mmd);
        let normal = CoordinateConverter::mmd_dir_to_lucid(normal_mmd).normalize();
        let up = Vec3::Y;
        let right = up.cross(normal).normalize();
        facades.push(LyricFacade {
            building_id,
            center,
            normal,
            right,
            up,
            width: face_w.max(8.0),
            height: panel_h,
        });
    }
}

fn hash_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

fn hash01(id: u32, salt: u32) -> f32 {
    (hash_u32(id.wrapping_mul(0x9E37_79B9) ^ salt) & 0xFFFF) as f32 / 65535.0
}
