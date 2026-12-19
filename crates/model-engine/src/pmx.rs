//! PMX 2.0 / 2.1 パーサー。
//!
//! 座標はファイルのまま（MMD 左手系 Y-up）で保持する。右手系への変換は描画の最終段
//! （`renderer` のモデル行列 `diag(1, 1, -1)`）で一度だけ行う。

use std::path::Path;

use glam::{Quat, Vec3, Vec4};

use crate::ModelError;
use crate::reader::Reader;

/// 頂点のスキニング方式。SDEF / QDEF は BDEF2 / BDEF4 として近似描画する。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Weight {
    Bdef1(i32),
    Bdef2 {
        bones: [i32; 2],
        w0: f32,
    },
    Bdef4 {
        bones: [i32; 4],
        w: [f32; 4],
    },
    Sdef {
        bones: [i32; 2],
        w0: f32,
        c: Vec3,
        r0: Vec3,
        r1: Vec3,
    },
}

impl Weight {
    /// GPU スキニング用に 4 本のボーンとウェイトへ正規化する（-1 は 0 番・重み 0）。
    pub fn as_bdef4(&self) -> ([u32; 4], [f32; 4]) {
        let (b, w): ([i32; 4], [f32; 4]) = match *self {
            Weight::Bdef1(b) => ([b, -1, -1, -1], [1.0, 0.0, 0.0, 0.0]),
            Weight::Bdef2 { bones, w0 } | Weight::Sdef { bones, w0, .. } => {
                ([bones[0], bones[1], -1, -1], [w0, 1.0 - w0, 0.0, 0.0])
            }
            Weight::Bdef4 { bones, w } => (bones, w),
        };
        let mut idx = [0u32; 4];
        let mut wt = [0f32; 4];
        for i in 0..4 {
            if b[i] >= 0 {
                idx[i] = b[i] as u32;
                wt[i] = w[i].max(0.0);
            }
        }
        let sum: f32 = wt.iter().sum();
        if sum > 1e-6 {
            wt.iter_mut().for_each(|x| *x /= sum);
        } else {
            wt = [1.0, 0.0, 0.0, 0.0];
        }
        (idx, wt)
    }
}

#[derive(Debug, Clone)]
pub struct Vertex {
    pub position: Vec3,
    pub normal: Vec3,
    pub uv: [f32; 2],
    pub weight: Weight,
    pub edge_scale: f32,
}

/// 材質の描画フラグ。
pub mod material_flags {
    pub const DOUBLE_SIDED: u8 = 0x01;
    pub const GROUND_SHADOW: u8 = 0x02;
    pub const CAST_SHADOW: u8 = 0x04;
    pub const RECEIVE_SHADOW: u8 = 0x08;
    pub const EDGE: u8 = 0x10;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SphereMode {
    None,
    Multiply,
    Add,
    SubTexture,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Toon {
    /// テクスチャ表の番号（-1 = なし）
    Texture(i32),
    /// 共有トゥーン toon01..toon10（0..9）。MMD 同梱物は使わず手続き的に生成する
    Shared(u8),
}

#[derive(Debug, Clone)]
pub struct Material {
    pub name: String,
    pub name_en: String,
    pub diffuse: Vec4,
    pub specular: Vec3,
    pub specular_power: f32,
    pub ambient: Vec3,
    pub flags: u8,
    pub edge_color: Vec4,
    pub edge_size: f32,
    pub texture: i32,
    pub sphere: i32,
    pub sphere_mode: SphereMode,
    pub toon: Toon,
    /// この材質が使う面インデックスの数（3 の倍数）
    pub index_count: u32,
}

impl Material {
    pub fn has(&self, flag: u8) -> bool {
        self.flags & flag != 0
    }
}

/// ボーンフラグ。
pub mod bone_flags {
    pub const TAIL_IS_BONE: u16 = 0x0001;
    pub const ROTATABLE: u16 = 0x0002;
    pub const TRANSLATABLE: u16 = 0x0004;
    pub const VISIBLE: u16 = 0x0008;
    pub const IK: u16 = 0x0020;
    pub const INHERIT_LOCAL: u16 = 0x0080;
    pub const INHERIT_ROTATION: u16 = 0x0100;
    pub const INHERIT_TRANSLATION: u16 = 0x0200;
    pub const FIXED_AXIS: u16 = 0x0400;
    pub const LOCAL_AXIS: u16 = 0x0800;
    pub const AFTER_PHYSICS: u16 = 0x1000;
    pub const EXTERNAL_PARENT: u16 = 0x2000;
}

#[derive(Debug, Clone)]
pub struct IkLink {
    pub bone: i32,
    /// 回転制限（ラジアン, MMD 左手系の XYZ オイラー）
    pub limits: Option<(Vec3, Vec3)>,
}

#[derive(Debug, Clone)]
pub struct Ik {
    pub target: i32,
    pub loops: u32,
    /// 1 回の反復で回せる角度の上限（ラジアン）
    pub limit_angle: f32,
    pub links: Vec<IkLink>,
}

#[derive(Debug, Clone)]
pub struct Bone {
    pub name: String,
    pub name_en: String,
    pub position: Vec3,
    pub parent: i32,
    pub layer: i32,
    pub flags: u16,
    /// 付与親と付与率（回転付与 / 移動付与）
    pub inherit: Option<(i32, f32)>,
    pub fixed_axis: Option<Vec3>,
    pub ik: Option<Ik>,
}

impl Bone {
    pub fn has(&self, flag: u16) -> bool {
        self.flags & flag != 0
    }
}

#[derive(Debug, Clone)]
pub enum MorphKind {
    /// (頂点番号, 移動量)
    Vertex(Vec<(u32, Vec3)>),
    /// (モーフ番号, 係数)
    Group(Vec<(i32, f32)>),
    /// (ボーン番号, 移動量, 回転)
    Bone(Vec<(i32, Vec3, Quat)>),
    /// 材質・UV・フリップ・インパルスなど第二段階で未対応のもの（読み飛ばす）
    Unsupported(u8),
}

#[derive(Debug, Clone)]
pub struct Morph {
    pub name: String,
    pub name_en: String,
    pub panel: u8,
    pub kind: MorphKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RigidMode {
    FollowBone,
    Physics,
    PhysicsWithBone,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RigidShape {
    Sphere,
    Box,
    Capsule,
}

#[derive(Debug, Clone)]
pub struct RigidBody {
    pub name: String,
    pub bone: i32,
    pub group: u8,
    /// 衝突するグループのビット（bit が 1 のグループとだけ当たる）
    pub mask: u16,
    pub shape: RigidShape,
    /// 球: x=半径 / 箱: 半分の大きさ / カプセル: x=半径 y=円柱部の高さ
    pub size: Vec3,
    /// モデル空間（MMD 座標）での位置と回転（オイラー角, ラジアン）
    pub position: Vec3,
    pub rotation: Vec3,
    pub mode: RigidMode,
}

#[derive(Debug, Clone)]
pub struct PmxModel {
    pub version: f32,
    pub name: String,
    pub name_en: String,
    pub comment: String,
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    /// テクスチャの相対パス（区切りは `/` に正規化済み）
    pub textures: Vec<String>,
    pub materials: Vec<Material>,
    pub bones: Vec<Bone>,
    pub morphs: Vec<Morph>,
    pub rigid_bodies: Vec<RigidBody>,
}

impl PmxModel {
    pub fn bone_index(&self, name: &str) -> Option<usize> {
        self.bones.iter().position(|b| b.name == name)
    }

    pub fn morph_index(&self, name: &str) -> Option<usize> {
        self.morphs.iter().position(|m| m.name == name)
    }

    /// 頂点の外接箱（MMD 座標）。
    pub fn bounds(&self) -> (Vec3, Vec3) {
        self.vertices.iter().fold(
            (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
            |(lo, hi), v| (lo.min(v.position), hi.max(v.position)),
        )
    }
}

struct Globals {
    utf8: bool,
    extra_uv: usize,
    vertex_idx: u8,
    texture_idx: u8,
    material_idx: u8,
    bone_idx: u8,
    morph_idx: u8,
    rigid_idx: u8,
}

impl Reader<'_> {
    fn text(&mut self, g: &Globals, w: &'static str) -> Result<String, ModelError> {
        let n = self.count(1, w)?;
        let b = self.bytes(n, w)?;
        Ok(if g.utf8 {
            String::from_utf8_lossy(b).into_owned()
        } else {
            let (s, _, _) = encoding_rs::UTF_16LE.decode(b);
            s.into_owned()
        })
    }

    /// ボーン・材質などの符号付きインデックス（-1 = なし）。
    fn index(&mut self, size: u8, w: &'static str) -> Result<i32, ModelError> {
        Ok(match size {
            1 => self.u8(w)? as i8 as i32,
            2 => self.u16(w)? as i16 as i32,
            _ => self.i32(w)?,
        })
    }

    /// 頂点インデックス（1/2 バイトは符号なし）。
    fn vindex(&mut self, size: u8, w: &'static str) -> Result<u32, ModelError> {
        Ok(match size {
            1 => self.u8(w)? as u32,
            2 => self.u16(w)? as u32,
            _ => self.i32(w)? as u32,
        })
    }
}

pub fn parse_pmx_file(path: impl AsRef<Path>) -> Result<PmxModel, ModelError> {
    let path = path.as_ref();
    let data = std::fs::read(path).map_err(|e| ModelError::Io(path.display().to_string(), e))?;
    parse_pmx(&data)
}

pub fn parse_pmx(data: &[u8]) -> Result<PmxModel, ModelError> {
    let mut r = Reader::new(data);
    if r.bytes(4, "magic")? != b"PMX " {
        return Err(ModelError::Format("PMX のヘッダーではありません".into()));
    }
    let version = r.f32("version")?;
    if !(1.95..=2.15).contains(&version) {
        return Err(ModelError::Format(format!(
            "未対応の PMX バージョン {version}"
        )));
    }
    let gcount = r.u8("globals")? as usize;
    let gb = r.bytes(gcount, "globals")?;
    if gb.len() < 8 {
        return Err(ModelError::Format(
            "PMX のグローバル設定が不足しています".into(),
        ));
    }
    let g = Globals {
        utf8: gb[0] == 1,
        extra_uv: gb[1].min(4) as usize,
        vertex_idx: gb[2],
        texture_idx: gb[3],
        material_idx: gb[4],
        bone_idx: gb[5],
        morph_idx: gb[6],
        rigid_idx: gb[7],
    };
    let name = r.text(&g, "name")?;
    let name_en = r.text(&g, "name_en")?;
    let comment = r.text(&g, "comment")?;
    let _comment_en = r.text(&g, "comment_en")?;

    // 頂点
    let n = r.count(32, "vertices")?;
    let mut vertices = Vec::with_capacity(n);
    let bi = g.bone_idx;
    for _ in 0..n {
        let position = Vec3::from(r.vec3("vertex")?);
        let normal = Vec3::from(r.vec3("vertex")?);
        let uv = r.vec2("vertex")?;
        for _ in 0..g.extra_uv {
            r.vec4("vertex_uv")?;
        }
        let weight = match r.u8("weight")? {
            0 => Weight::Bdef1(r.index(bi, "weight")?),
            1 => {
                let bones = [r.index(bi, "weight")?, r.index(bi, "weight")?];
                Weight::Bdef2 {
                    bones,
                    w0: r.f32("weight")?,
                }
            }
            2 | 4 => {
                let bones = [
                    r.index(bi, "weight")?,
                    r.index(bi, "weight")?,
                    r.index(bi, "weight")?,
                    r.index(bi, "weight")?,
                ];
                Weight::Bdef4 {
                    bones,
                    w: r.vec4("weight")?,
                }
            }
            3 => {
                let bones = [r.index(bi, "weight")?, r.index(bi, "weight")?];
                let w0 = r.f32("weight")?;
                let c = Vec3::from(r.vec3("sdef")?);
                let r0 = Vec3::from(r.vec3("sdef")?);
                let r1 = Vec3::from(r.vec3("sdef")?);
                Weight::Sdef {
                    bones,
                    w0,
                    c,
                    r0,
                    r1,
                }
            }
            t => return Err(ModelError::Format(format!("不明なウェイト種別 {t}"))),
        };
        let edge_scale = r.f32("edge")?;
        vertices.push(Vertex {
            position,
            normal,
            uv,
            weight,
            edge_scale,
        });
    }

    // 面
    let n = r.count(g.vertex_idx as usize, "faces")?;
    let mut indices = Vec::with_capacity(n);
    for _ in 0..n {
        let i = r.vindex(g.vertex_idx, "faces")?;
        if i as usize >= vertices.len() {
            return Err(ModelError::Format(format!("面の頂点番号 {i} が範囲外です")));
        }
        indices.push(i);
    }

    // テクスチャ
    let n = r.count(4, "textures")?;
    let mut textures = Vec::with_capacity(n);
    for _ in 0..n {
        textures.push(r.text(&g, "texture")?.replace('\\', "/"));
    }

    // 材質
    let n = r.count(60, "materials")?;
    let mut materials = Vec::with_capacity(n);
    let ti = g.texture_idx;
    for _ in 0..n {
        let name = r.text(&g, "material")?;
        let name_en = r.text(&g, "material")?;
        let diffuse = Vec4::from(r.vec4("material")?);
        let specular = Vec3::from(r.vec3("material")?);
        let specular_power = r.f32("material")?;
        let ambient = Vec3::from(r.vec3("material")?);
        let flags = r.u8("material")?;
        let edge_color = Vec4::from(r.vec4("material")?);
        let edge_size = r.f32("material")?;
        let texture = r.index(ti, "material")?;
        let sphere = r.index(ti, "material")?;
        let sphere_mode = match r.u8("material")? {
            1 => SphereMode::Multiply,
            2 => SphereMode::Add,
            3 => SphereMode::SubTexture,
            _ => SphereMode::None,
        };
        let toon = if r.u8("material")? == 1 {
            Toon::Shared(r.u8("material")?)
        } else {
            Toon::Texture(r.index(ti, "material")?)
        };
        let _memo = r.text(&g, "material")?;
        let index_count = r.i32("material")?.max(0) as u32;
        materials.push(Material {
            name,
            name_en,
            diffuse,
            specular,
            specular_power,
            ambient,
            flags,
            edge_color,
            edge_size,
            texture,
            sphere,
            sphere_mode,
            toon,
            index_count,
        });
    }
    let used: u64 = materials.iter().map(|m| m.index_count as u64).sum();
    if used > indices.len() as u64 {
        return Err(ModelError::Format(
            "材質の面数が面の総数を超えています".into(),
        ));
    }

    // ボーン
    let n = r.count(20, "bones")?;
    let mut bones = Vec::with_capacity(n);
    for _ in 0..n {
        let name = r.text(&g, "bone")?;
        let name_en = r.text(&g, "bone")?;
        let position = Vec3::from(r.vec3("bone")?);
        let parent = r.index(bi, "bone")?;
        let layer = r.i32("bone")?;
        let flags = r.u16("bone")?;
        if flags & bone_flags::TAIL_IS_BONE != 0 {
            r.index(bi, "bone_tail")?;
        } else {
            r.vec3("bone_tail")?;
        }
        let inherit =
            if flags & (bone_flags::INHERIT_ROTATION | bone_flags::INHERIT_TRANSLATION) != 0 {
                Some((r.index(bi, "bone_inherit")?, r.f32("bone_inherit")?))
            } else {
                None
            };
        let fixed_axis = if flags & bone_flags::FIXED_AXIS != 0 {
            Some(Vec3::from(r.vec3("bone_axis")?))
        } else {
            None
        };
        if flags & bone_flags::LOCAL_AXIS != 0 {
            r.vec3("bone_local")?;
            r.vec3("bone_local")?;
        }
        if flags & bone_flags::EXTERNAL_PARENT != 0 {
            r.i32("bone_external")?;
        }
        let ik = if flags & bone_flags::IK != 0 {
            let target = r.index(bi, "ik")?;
            let loops = r.i32("ik")?.clamp(0, 1000) as u32;
            let limit_angle = r.f32("ik")?;
            let ln = r.count(bi as usize + 1, "ik_links")?;
            let mut links = Vec::with_capacity(ln);
            for _ in 0..ln {
                let bone = r.index(bi, "ik_link")?;
                let limits = if r.u8("ik_link")? == 1 {
                    Some((
                        Vec3::from(r.vec3("ik_link")?),
                        Vec3::from(r.vec3("ik_link")?),
                    ))
                } else {
                    None
                };
                links.push(IkLink { bone, limits });
            }
            Some(Ik {
                target,
                loops,
                limit_angle,
                links,
            })
        } else {
            None
        };
        bones.push(Bone {
            name,
            name_en,
            position,
            parent,
            layer,
            flags,
            inherit,
            fixed_axis,
            ik,
        });
    }

    // モーフ
    let n = r.count(12, "morphs")?;
    let mut morphs = Vec::with_capacity(n);
    for _ in 0..n {
        let name = r.text(&g, "morph")?;
        let name_en = r.text(&g, "morph")?;
        let panel = r.u8("morph")?;
        let kind_id = r.u8("morph")?;
        let cnt = r.count(1, "morph_offsets")?;
        let kind = match kind_id {
            0 => {
                let mut v = Vec::with_capacity(cnt);
                for _ in 0..cnt {
                    v.push((r.index(g.morph_idx, "group_morph")?, r.f32("group_morph")?));
                }
                MorphKind::Group(v)
            }
            1 => {
                let mut v = Vec::with_capacity(cnt);
                for _ in 0..cnt {
                    v.push((
                        r.vindex(g.vertex_idx, "vertex_morph")?,
                        Vec3::from(r.vec3("vertex_morph")?),
                    ));
                }
                MorphKind::Vertex(v)
            }
            2 => {
                let mut v = Vec::with_capacity(cnt);
                for _ in 0..cnt {
                    let b = r.index(bi, "bone_morph")?;
                    let t = Vec3::from(r.vec3("bone_morph")?);
                    let q = r.vec4("bone_morph")?;
                    v.push((b, t, Quat::from_xyzw(q[0], q[1], q[2], q[3]).normalize()));
                }
                MorphKind::Bone(v)
            }
            3..=7 => {
                for _ in 0..cnt {
                    r.vindex(g.vertex_idx, "uv_morph")?;
                    r.vec4("uv_morph")?;
                }
                MorphKind::Unsupported(kind_id)
            }
            8 => {
                for _ in 0..cnt {
                    r.index(g.material_idx, "material_morph")?;
                    r.bytes(1 + 112, "material_morph")?;
                }
                MorphKind::Unsupported(kind_id)
            }
            9 => {
                for _ in 0..cnt {
                    r.index(g.morph_idx, "flip_morph")?;
                    r.f32("flip_morph")?;
                }
                MorphKind::Unsupported(kind_id)
            }
            10 => {
                for _ in 0..cnt {
                    r.index(g.rigid_idx, "impulse_morph")?;
                    r.bytes(1 + 24, "impulse_morph")?;
                }
                MorphKind::Unsupported(kind_id)
            }
            t => return Err(ModelError::Format(format!("不明なモーフ種別 {t}"))),
        };
        morphs.push(Morph {
            name,
            name_en,
            panel,
            kind,
        });
    }

    // 表示枠（読み飛ばし）
    let n = r.count(9, "display_frames")?;
    for _ in 0..n {
        r.text(&g, "display")?;
        r.text(&g, "display")?;
        r.u8("display")?;
        let c = r.count(2, "display_items")?;
        for _ in 0..c {
            let is_morph = r.u8("display_item")? == 1;
            r.index(if is_morph { g.morph_idx } else { bi }, "display_item")?;
        }
    }

    // 剛体（物理ボーンの判定に使う）。欠けていても描画はできるので寛容に扱う
    let mut rigid_bodies = Vec::new();
    if r.remaining() >= 4 {
        let n = r.count(80, "rigid_bodies")?;
        for _ in 0..n {
            let name = r.text(&g, "rigid")?;
            r.text(&g, "rigid")?;
            let bone = r.index(bi, "rigid")?;
            let group = r.u8("rigid")?;
            let mask = r.u16("rigid")?;
            let shape = match r.u8("rigid")? {
                0 => RigidShape::Sphere,
                1 => RigidShape::Box,
                _ => RigidShape::Capsule,
            };
            let size = Vec3::from(r.vec3("rigid")?);
            let position = Vec3::from(r.vec3("rigid")?);
            let rotation = Vec3::from(r.vec3("rigid")?);
            // 質量・減衰・反発・摩擦は使わない
            r.bytes(4 * 5, "rigid")?;
            let mode = match r.u8("rigid")? {
                0 => RigidMode::FollowBone,
                1 => RigidMode::Physics,
                _ => RigidMode::PhysicsWithBone,
            };
            rigid_bodies.push(RigidBody {
                name,
                bone,
                group,
                mask,
                shape,
                size,
                position,
                rotation,
                mode,
            });
        }
    }

    Ok(PmxModel {
        version,
        name,
        name_en,
        comment,
        vertices,
        indices,
        textures,
        materials,
        bones,
        morphs,
        rigid_bodies,
    })
}
