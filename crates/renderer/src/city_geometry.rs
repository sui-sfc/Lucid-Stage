//! SCAN CITY 系譜の 3D 都市背景ジオメトリ・ステージ帯・歌詞表示用ビル側面カタログ。
//!
//! すべての建築物・ステージは MMD 座標系で配置し、`CoordinateConverter::mmd_point_to_lucid` を
//! 通じて Lucid 右手系へ変換する（P0 カメラ互換性を 100% 保証）。

use bytemuck::{Pod, Zeroable};
use camera_engine::{CoordinateConverter, EvaluatedCamera, project_world_to_screen};
use glam::Vec3;

/// SCAN CITY 共通頂点形式。
/// `uv_meta`: `[u_world, v_world, material_kind, building_seed]`
/// - `material_kind = 0.0`: ビル本体（窓・スキャンライン・深度書き込み）
/// - `material_kind = 1.0`: ネオンワイヤーフレーム稜線・階層リブ
/// - `material_kind = 2.0`: ステージ帯・床面グリッド・接地リング
/// - `material_kind = 3.0`: 人型シルエット
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct CityVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv_meta: [f32; 4],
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

/// 静的 SCAN CITY ジオメトリ。
pub struct ScanCityGeometry {
    pub solid_vertices: Vec<CityVertex>,
    pub line_vertices: Vec<CityVertex>,
    pub lyric_facades: Vec<LyricFacade>,
}

const MAT_BUILDING: f32 = 0.0;
const MAT_NEON_LINE: f32 = 1.0;
const MAT_STAGE_FLOOR: f32 = 2.0;

impl ScanCityGeometry {
    /// 3D ビル群＋ステージ帯＋ビル側面カタログを決定的に生成する。
    pub fn build(seed: u32) -> Self {
        let mut solid = Vec::new();
        let mut lines = Vec::new();
        let mut facades = Vec::new();

        // 1. ステージ帯＆都市床面 (y = 0, -240..=240)
        build_stage_and_ground(&mut solid, &mut lines);

        // 2. 3D ビル群の街区配置（中央ステージ半径 28 以内は完全に空け、大通りも確保）
        let mut building_id = 0u32;
        let cell = 20.0_f32;
        for gx in -8..=8 {
            for gz in -8..=8 {
                let cx = (gx as f32) * cell;
                let cz = (gz as f32) * cell;
                let dist = (cx * cx + cz * cz).sqrt();

                // 中央ステージ帯＋カメラ移動用のクリアランス
                if dist < 30.0 || dist > 175.0 {
                    continue;
                }
                // X=0 / Z=0 のメイン大通りを空けて奥行き抜けと都市感を作る
                if gx == 0 || gz == 0 {
                    continue;
                }

                let h1 = hash_u32(seed ^ ((gx as u32).wrapping_mul(73856093)) ^ ((gz as u32).wrapping_mul(19349663)));
                let h2 = hash_u32(h1.wrapping_mul(2654435761));
                let h3 = hash_u32(h2.wrapping_mul(2246822519));

                // 適度な空き地・広場を残して抜けを作る
                if (h1 % 100) < 16 {
                    continue;
                }

                let r1 = (h1 & 0xFFFF) as f32 / 65535.0;
                let r2 = (h2 & 0xFFFF) as f32 / 65535.0;
                let r3 = (h3 & 0xFFFF) as f32 / 65535.0;

                let jitter_x = (r1 - 0.5) * 3.5;
                let jitter_z = (r2 - 0.5) * 3.5;
                let bx = cx + jitter_x;
                let bz = cz + jitter_z;

                let w = 9.5 + r1 * 6.5;
                let d = 9.5 + r2 * 6.5;

                // 内周は中〜高層で見栄え良く、中景に超高層、最外周は緩やかに落とす
                let radial_profile = if dist < 55.0 {
                    0.72 + 0.35 * r3
                } else if dist < 115.0 {
                    0.90 + 0.55 * r3
                } else {
                    0.45 + 0.45 * r3
                };
                let height = (22.0 + 68.0 * radial_profile).clamp(18.0, 118.0);
                let b_seed = (building_id as f32) * 0.137 + r3;

                push_building_tower(
                    &mut solid,
                    &mut lines,
                    Vec3::new(bx, 0.0, bz),
                    w,
                    d,
                    height,
                    b_seed,
                    r1 > 0.52,
                    r2 > 0.65,
                );

                // 中央ステージ外周（最前列〜2列目）の高層ビル側面を歌詞投影候補として登録
                if dist >= 30.0 && dist <= 82.0 && height >= 26.0 {
                    register_building_facades(
                        &mut facades,
                        building_id,
                        Vec3::new(bx, 0.0, bz),
                        w,
                        d,
                        height,
                    );
                }

                building_id += 1;
            }
        }

        Self {
            solid_vertices: solid,
            line_vertices: lines,
            lyric_facades: facades,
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
        if dist < 24.0 || dist > 125.0 {
            continue;
        }
        let dir = to_facade / dist;
        // カメラ前方にあること
        let view_align = dir.dot(cam_fwd);
        if view_align < 0.62 {
            continue;
        }
        // ビルの側面がカメラ側を正面寄りに向いていること（可読性優先）
        let facing = f.normal.dot(-dir);
        if facing < 0.58 {
            continue;
        }

        let Some(sp) = project_world_to_screen(camera.view_proj, f.center, width, height) else {
            continue;
        };
        let sx = sp.x / w;
        let sy = sp.y / h;

        // 画面端で切れない安全領域（左右端から 14% 内側、上下 14%..64%）
        if !(0.14..=0.86).contains(&sx) || !(0.12..=0.64).contains(&sy) {
            continue;
        }

        // 中央セーフゾーン（モデルが立つ中央下部: x ∈ [0.33, 0.67], y >= 0.34）は絶対に避ける
        let in_center_safe_zone = (0.33..=0.67).contains(&sx) && sy >= 0.34;
        if in_center_safe_zone {
            continue;
        }

        // スコア: 手前（遮蔽されにくい最前列ビル） + 正面向き + 画面上部寄り + 広い壁面
        let near_bonus = 1.0 - ((dist - 40.0).max(0.0) / 85.0).clamp(0.0, 1.0);
        let upper_bonus = if sy < 0.38 { 0.45 } else { 0.15 };
        let width_bonus = (f.width / 15.0).clamp(0.4, 1.2);
        let score = near_bonus * 2.4 + facing * 2.2 + view_align * 1.2 + upper_bonus + width_bonus * 0.4;

        if best.map(|(s, _)| score > s).unwrap_or(true) {
            best = Some((score, f));
        }
    }

    if let Some((_, chosen)) = best {
        return chosen;
    }

    // 極端なカメラ角度でも中央セーフゾーン上方に建築サイネージ面を配置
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

fn build_stage_and_ground(solid: &mut Vec<CityVertex>, lines: &mut Vec<CityVertex>) {
    // 地面プレート（y = 0, MMD [-240..240]）
    let ext = 240.0_f32;
    let corners_mmd = [
        Vec3::new(-ext, 0.0, -ext),
        Vec3::new(ext, 0.0, -ext),
        Vec3::new(ext, 0.0, ext),
        Vec3::new(-ext, 0.0, ext),
    ];
    let v = corners_mmd.map(|p| {
        let lp = CoordinateConverter::mmd_point_to_lucid(p);
        CityVertex {
            position: lp.to_array(),
            normal: [0.0, 1.0, 0.0],
            uv_meta: [p.x, p.z, MAT_STAGE_FLOOR, 0.0],
        }
    });
    solid.extend_from_slice(&[v[0], v[1], v[2], v[0], v[2], v[3]]);

    // ステージ接地リング（足元が浮かないよう原点周囲に同心円ネオンリングを配置）
    let ring_radii = [4.5_f32, 9.5, 16.0, 23.5];
    let segs = 64u32;
    for (ri, &rad) in ring_radii.iter().enumerate() {
        let seed = 0.25 + (ri as f32) * 0.2;
        for i in 0..segs {
            let a0 = (i as f32) / (segs as f32) * std::f32::consts::TAU;
            let a1 = ((i + 1) as f32) / (segs as f32) * std::f32::consts::TAU;
            push_mmd_line(
                lines,
                Vec3::new(a0.cos() * rad, 0.03, a0.sin() * rad),
                Vec3::new(a1.cos() * rad, 0.03, a1.sin() * rad),
                MAT_STAGE_FLOOR,
                seed,
            );
        }
    }

    // 都市グリッド線（10 単位間隔、中央ステージを貫通して奥行き遠近を明確化）
    let grid_ext = 180;
    let step = 10;
    let mut g = -grid_ext;
    while g <= grid_ext {
        let gf = g as f32;
        let is_major = g % 20 == 0;
        let seed = if is_major { 0.85 } else { 0.35 };
        push_mmd_line(
            lines,
            Vec3::new(gf, 0.02, -(grid_ext as f32)),
            Vec3::new(gf, 0.02, grid_ext as f32),
            MAT_STAGE_FLOOR,
            seed,
        );
        push_mmd_line(
            lines,
            Vec3::new(-(grid_ext as f32), 0.02, gf),
            Vec3::new(grid_ext as f32, 0.02, gf),
            MAT_STAGE_FLOOR,
            seed,
        );
        g += step;
    }
}

#[allow(clippy::too_many_arguments)]
fn push_building_tower(
    solid: &mut Vec<CityVertex>,
    lines: &mut Vec<CityVertex>,
    base_mmd: Vec3,
    width: f32,
    depth: f32,
    height: f32,
    b_seed: f32,
    has_setback: bool,
    has_spire: bool,
) {
    if has_setback && height > 36.0 {
        let h1 = height * 0.68;
        let h2 = height - h1;
        push_mmd_building_box(solid, lines, base_mmd, width, depth, h1, b_seed);
        push_mmd_building_box(
            solid,
            lines,
            base_mmd + Vec3::Y * h1,
            width * 0.68,
            depth * 0.68,
            h2,
            b_seed + 0.37,
        );
    } else {
        push_mmd_building_box(solid, lines, base_mmd, width, depth, height, b_seed);
    }

    if has_spire {
        let spire_h = 6.0 + (b_seed.fract() * 10.0);
        push_mmd_line(
            lines,
            base_mmd + Vec3::Y * height,
            base_mmd + Vec3::Y * (height + spire_h),
            MAT_NEON_LINE,
            b_seed,
        );
    }
}

fn push_mmd_building_box(
    solid: &mut Vec<CityVertex>,
    lines: &mut Vec<CityVertex>,
    base_mmd: Vec3,
    w: f32,
    d: f32,
    h: f32,
    b_seed: f32,
) {
    let hw = w * 0.5;
    let hd = d * 0.5;
    let x0 = base_mmd.x - hw;
    let x1 = base_mmd.x + hw;
    let y0 = base_mmd.y;
    let y1 = base_mmd.y + h;
    let z0 = base_mmd.z - hd;
    let z1 = base_mmd.z + hd;

    // 4側面 + 屋上面（MMD 座標で定義して Lucid へ変換）
    let quads: [([Vec3; 4], Vec3, f32); 5] = [
        // -Z face (MMD 手前向き)
        (
            [
                Vec3::new(x0, y0, z0),
                Vec3::new(x1, y0, z0),
                Vec3::new(x1, y1, z0),
                Vec3::new(x0, y1, z0),
            ],
            -Vec3::Z,
            w,
        ),
        // +Z face
        (
            [
                Vec3::new(x1, y0, z1),
                Vec3::new(x0, y0, z1),
                Vec3::new(x0, y1, z1),
                Vec3::new(x1, y1, z1),
            ],
            Vec3::Z,
            w,
        ),
        // -X face
        (
            [
                Vec3::new(x0, y0, z1),
                Vec3::new(x0, y0, z0),
                Vec3::new(x0, y1, z0),
                Vec3::new(x0, y1, z1),
            ],
            -Vec3::X,
            d,
        ),
        // +X face
        (
            [
                Vec3::new(x1, y0, z0),
                Vec3::new(x1, y0, z1),
                Vec3::new(x1, y1, z1),
                Vec3::new(x1, y1, z0),
            ],
            Vec3::X,
            d,
        ),
        // +Y roof
        (
            [
                Vec3::new(x0, y1, z0),
                Vec3::new(x1, y1, z0),
                Vec3::new(x1, y1, z1),
                Vec3::new(x0, y1, z1),
            ],
            Vec3::Y,
            w,
        ),
    ];

    for (fi, (pts, n_mmd, span_u)) in quads.iter().enumerate() {
        let n_lucid = CoordinateConverter::mmd_dir_to_lucid(*n_mmd).to_array();
        let uvs = if fi == 4 {
            // 屋上は窓を描かないよう v を負値フラグにする
            [[0.0, -1.0], [*span_u, -1.0], [*span_u, -1.0], [0.0, -1.0]]
        } else {
            [[0.0, 0.0], [*span_u, 0.0], [*span_u, h], [0.0, h]]
        };
        let verts = [0, 1, 2, 3].map(|k| CityVertex {
            position: CoordinateConverter::mmd_point_to_lucid(pts[k]).to_array(),
            normal: n_lucid,
            uv_meta: [uvs[k][0], uvs[k][1], MAT_BUILDING, b_seed],
        });
        solid.extend_from_slice(&[
            verts[0], verts[1], verts[2], verts[0], verts[2], verts[3],
        ]);
    }

    // ネオン稜線（垂直 4 本 + 屋上枠 4 本 + 中間階リブ）
    let corners_bot = [
        Vec3::new(x0, y0, z0),
        Vec3::new(x1, y0, z0),
        Vec3::new(x1, y0, z1),
        Vec3::new(x0, y0, z1),
    ];
    let corners_top = [
        Vec3::new(x0, y1, z0),
        Vec3::new(x1, y1, z0),
        Vec3::new(x1, y1, z1),
        Vec3::new(x0, y1, z1),
    ];
    for i in 0..4 {
        let j = (i + 1) % 4;
        push_mmd_line(lines, corners_bot[i], corners_top[i], MAT_NEON_LINE, b_seed);
        push_mmd_line(lines, corners_top[i], corners_top[j], MAT_NEON_LINE, b_seed);
    }

    // 12 単位ごとに水平ネオンリブを追加（SCAN CITY の階調感）
    let mut fy = y0 + 12.0;
    while fy < y1 - 3.0 {
        let ring = [
            Vec3::new(x0, fy, z0),
            Vec3::new(x1, fy, z0),
            Vec3::new(x1, fy, z1),
            Vec3::new(x0, fy, z1),
        ];
        for i in 0..4 {
            let j = (i + 1) % 4;
            push_mmd_line(lines, ring[i], ring[j], MAT_NEON_LINE, b_seed + 0.05);
        }
        fy += 12.0;
    }
}

fn register_building_facades(
    facades: &mut Vec<LyricFacade>,
    building_id: u32,
    base_mmd: Vec3,
    w: f32,
    d: f32,
    h: f32,
) {
    // カメラ視点 (y≈10..15) から見上げやすい中層〜上層帯に歌詞パネルを登録
    let panel_y = (h * 0.42).clamp(16.0, 32.0).min(h - 5.0);
    let panel_h = (w.min(d) * 0.34).clamp(4.2, 6.2);
    let hw = w * 0.5;
    let hd = d * 0.5;
    let eps = 0.28_f32;

    // 4 側面すべてを登録し、どの方向からカメラが回っても正面側の壁を選べるようにする
    let defs = [
        (
            Vec3::new(base_mmd.x, panel_y, base_mmd.z - hd - eps),
            -Vec3::Z,
            w * 0.90,
        ),
        (
            Vec3::new(base_mmd.x, panel_y, base_mmd.z + hd + eps),
            Vec3::Z,
            w * 0.90,
        ),
        (
            Vec3::new(base_mmd.x - hw - eps, panel_y, base_mmd.z),
            -Vec3::X,
            d * 0.90,
        ),
        (
            Vec3::new(base_mmd.x + hw + eps, panel_y, base_mmd.z),
            Vec3::X,
            d * 0.90,
        ),
    ];

    let to_origin = Vec3::new(-base_mmd.x, 0.0, -base_mmd.z).normalize_or_zero();
    for (center_mmd, normal_mmd, face_w) in defs {
        // ステージ中心側または大通り側を向く面だけを登録し、背後ビルの遮蔽を避ける
        if normal_mmd.dot(to_origin) < -0.05 {
            continue;
        }
        let center = CoordinateConverter::mmd_point_to_lucid(center_mmd);
        let normal = CoordinateConverter::mmd_dir_to_lucid(normal_mmd).normalize();
        let up = Vec3::Y;
        // 壁を外から正面に見たときの右方向ベクトル = up × normal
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

fn push_mmd_line(
    lines: &mut Vec<CityVertex>,
    a_mmd: Vec3,
    b_mmd: Vec3,
    mat: f32,
    seed: f32,
) {
    let a = CoordinateConverter::mmd_point_to_lucid(a_mmd);
    let b = CoordinateConverter::mmd_point_to_lucid(b_mmd);
    lines.push(CityVertex {
        position: a.to_array(),
        normal: [0.0, 1.0, 0.0],
        uv_meta: [a_mmd.x, a_mmd.y, mat, seed],
    });
    lines.push(CityVertex {
        position: b.to_array(),
        normal: [0.0, 1.0, 0.0],
        uv_meta: [b_mmd.x, b_mmd.y, mat, seed],
    });
}

fn hash_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}
