//! モーション VMD（ボーン・表情・IK 有効/無効）の解析とキーフレーム評価。
//!
//! 補間は P0 のカメラと同じ `camera_engine::eval_mmd_bezier` を使う。

use std::collections::HashMap;
use std::path::Path;

use camera_engine::eval_mmd_bezier;
use glam::{Quat, Vec3};
use vmd_core::BezierControlPoints;

use crate::ModelError;
use crate::reader::{Reader, sjis};

#[derive(Debug, Clone, Copy)]
pub struct BoneKey {
    pub frame: u32,
    pub translation: Vec3,
    pub rotation: Quat,
    /// X / Y / Z / 回転 のベジェ制御点
    pub curves: [BezierControlPoints; 4],
}

#[derive(Debug, Clone, Copy)]
pub struct MorphKey {
    pub frame: u32,
    pub weight: f32,
}

#[derive(Debug, Clone)]
pub struct IkKey {
    pub frame: u32,
    pub enabled: Vec<(String, bool)>,
}

#[derive(Debug, Clone, Default)]
pub struct VmdMotion {
    pub model_name: String,
    /// ボーン名 → フレーム順のキー
    pub bones: HashMap<String, Vec<BoneKey>>,
    pub morphs: HashMap<String, Vec<MorphKey>>,
    pub ik: Vec<IkKey>,
}

impl VmdMotion {
    /// 最後のキーフレーム番号。
    pub fn last_frame(&self) -> u32 {
        let b = self
            .bones
            .values()
            .filter_map(|k| k.last())
            .map(|k| k.frame)
            .max()
            .unwrap_or(0);
        let m = self
            .morphs
            .values()
            .filter_map(|k| k.last())
            .map(|k| k.frame)
            .max()
            .unwrap_or(0);
        b.max(m)
    }

    /// 別の VMD（リップ・表情モーションなど）を重ねる。同名トラックは後から読んだ方で置き換える。
    pub fn merge(&mut self, other: VmdMotion) {
        self.bones.extend(other.bones);
        self.morphs.extend(other.morphs);
        if !other.ik.is_empty() {
            self.ik = other.ik;
        }
    }
}

pub fn parse_vmd_motion_file(path: impl AsRef<Path>) -> Result<VmdMotion, ModelError> {
    let path = path.as_ref();
    let data = std::fs::read(path).map_err(|e| ModelError::Io(path.display().to_string(), e))?;
    parse_vmd_motion(&data)
}

pub fn parse_vmd_motion(data: &[u8]) -> Result<VmdMotion, ModelError> {
    let mut r = Reader::new(data);
    let header = r.bytes(30, "vmd_header")?;
    let name_len = if header.starts_with(b"Vocaloid Motion Data 0002") {
        20
    } else if header.starts_with(b"Vocaloid Motion Data file") {
        10
    } else {
        return Err(ModelError::Format("VMD のヘッダーではありません".into()));
    };
    let model_name = sjis(r.bytes(name_len, "vmd_model")?);
    let mut m = VmdMotion {
        model_name,
        ..Default::default()
    };

    let n = r.count(111, "bone_frames")?;
    for _ in 0..n {
        let name = sjis(r.bytes(15, "bone_frame")?);
        let frame = r.u32("bone_frame")?;
        let translation = Vec3::from(r.vec3("bone_frame")?);
        let q = r.vec4("bone_frame")?;
        let ip = r.bytes(64, "bone_frame")?;
        let cp = |c: usize| BezierControlPoints {
            x1: ip[c],
            y1: ip[c + 4],
            x2: ip[c + 8],
            y2: ip[c + 12],
        };
        let rotation = Quat::from_xyzw(q[0], q[1], q[2], q[3]);
        let rotation = if rotation.length_squared() > 1e-8 {
            rotation.normalize()
        } else {
            Quat::IDENTITY
        };
        m.bones.entry(name).or_default().push(BoneKey {
            frame,
            translation,
            rotation,
            curves: [cp(0), cp(1), cp(2), cp(3)],
        });
    }

    let n = r.count(23, "morph_frames")?;
    for _ in 0..n {
        let name = sjis(r.bytes(15, "morph_frame")?);
        let frame = r.u32("morph_frame")?;
        let weight = r.f32("morph_frame")?;
        m.morphs
            .entry(name)
            .or_default()
            .push(MorphKey { frame, weight });
    }

    // カメラ・照明・セルフ影は読み飛ばし、IK 有効/無効だけ拾う（古い VMD では無い）
    let skip = |r: &mut Reader, size: usize, w: &'static str| -> Result<bool, ModelError> {
        if r.remaining() < 4 {
            return Ok(false);
        }
        let n = r.count(size, w)?;
        r.bytes(n * size, w)?;
        Ok(true)
    };
    if skip(&mut r, 61, "camera_frames")?
        && skip(&mut r, 28, "light_frames")?
        && skip(&mut r, 9, "shadow_frames")?
        && r.remaining() >= 4
    {
        let n = r.count(9, "ik_frames")?;
        for _ in 0..n {
            let frame = r.u32("ik_frame")?;
            r.u8("ik_frame")?;
            let c = r.count(21, "ik_frame")?;
            let mut enabled = Vec::with_capacity(c);
            for _ in 0..c {
                let name = sjis(r.bytes(20, "ik_frame")?);
                enabled.push((name, r.u8("ik_frame")? != 0));
            }
            m.ik.push(IkKey { frame, enabled });
        }
    }

    for keys in m.bones.values_mut() {
        keys.sort_by_key(|k| k.frame);
    }
    for keys in m.morphs.values_mut() {
        keys.sort_by_key(|k| k.frame);
    }
    m.ik.sort_by_key(|k| k.frame);
    Ok(m)
}

/// `keys` の中で `frame` を挟む 2 つの位置と補間位置 `x (0..1)` を返す。
fn bracket<K>(keys: &[K], frame: f64, f: impl Fn(&K) -> u32) -> Option<(usize, usize, f64)> {
    if keys.is_empty() {
        return None;
    }
    let i = keys.partition_point(|k| f64::from(f(k)) <= frame);
    if i == 0 {
        return Some((0, 0, 0.0));
    }
    if i >= keys.len() {
        let l = keys.len() - 1;
        return Some((l, l, 0.0));
    }
    let (a, b) = (f(&keys[i - 1]) as f64, f(&keys[i]) as f64);
    Some((i - 1, i, ((frame - a) / (b - a).max(1e-9)).clamp(0.0, 1.0)))
}

/// ボーンのキーを評価して (移動, 回転) を返す。
pub fn eval_bone(keys: &[BoneKey], frame: f64) -> (Vec3, Quat) {
    let Some((a, b, x)) = bracket(keys, frame, |k| k.frame) else {
        return (Vec3::ZERO, Quat::IDENTITY);
    };
    let (ka, kb) = (&keys[a], &keys[b]);
    if a == b {
        return (ka.translation, ka.rotation);
    }
    let c = &kb.curves;
    let t = Vec3::new(
        eval_mmd_bezier(c[0], x),
        eval_mmd_bezier(c[1], x),
        eval_mmd_bezier(c[2], x),
    );
    let tr = ka.translation + (kb.translation - ka.translation) * t;
    let rot = ka.rotation.slerp(kb.rotation, eval_mmd_bezier(c[3], x));
    (tr, rot)
}

/// 表情キーを線形補間する（VMD の表情は補間曲線を持たない）。
pub fn eval_morph(keys: &[MorphKey], frame: f64) -> f32 {
    match bracket(keys, frame, |k| k.frame) {
        None => 0.0,
        Some((a, b, x)) => keys[a].weight + (keys[b].weight - keys[a].weight) * x as f32,
    }
}

/// `frame` 時点の IK 有効/無効（キーが無いボーンは有効）。
pub fn ik_enabled(keys: &[IkKey], frame: f64, name: &str) -> bool {
    let i = keys.partition_point(|k| f64::from(k.frame) <= frame);
    if i == 0 {
        return true;
    }
    keys[i - 1]
        .enabled
        .iter()
        .find(|(n, _)| n == name)
        .is_none_or(|(_, e)| *e)
}
