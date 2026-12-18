//! 検証用の PMX / モーション VMD 書き出しと、権利問題の無い合成テストモデル（棒人形）の生成。
//!
//! 実モデル・実モーションをリポジトリに含めないため、テストと `generate-fixtures` はここで作った素材を使う。

use glam::{EulerRot, Quat, Vec3};

use crate::motion::{BoneKey, MorphKey, VmdMotion};
use vmd_core::BezierControlPoints;

fn text(out: &mut Vec<u8>, s: &str) {
    out.extend((s.len() as i32).to_le_bytes());
    out.extend(s.as_bytes());
}
fn f(out: &mut Vec<u8>, v: &[f32]) {
    v.iter().for_each(|x| out.extend(x.to_le_bytes()));
}
fn i(out: &mut Vec<u8>, v: i32) {
    out.extend(v.to_le_bytes());
}

/// 合成モデルのボーン定義: (名前, 位置, 親, フラグ)
const BONES: &[(&str, [f32; 3], i32, u16)] = &[
    ("全ての親", [0.0, 0.0, 0.0], -1, 0x001E),
    ("センター", [0.0, 8.0, 0.0], 0, 0x001E),
    ("上半身", [0.0, 10.5, 0.0], 1, 0x001A),
    ("首", [0.0, 15.0, 0.0], 2, 0x001A),
    ("頭", [0.0, 16.0, 0.0], 3, 0x001A),
    ("下半身", [0.0, 10.5, 0.0], 1, 0x001A),
    ("左足", [1.0, 10.0, 0.0], 5, 0x001A),
    ("左ひざ", [1.0, 5.5, 0.0], 6, 0x001A),
    ("左足首", [1.0, 1.0, 0.0], 7, 0x001A),
    ("右足", [-1.0, 10.0, 0.0], 5, 0x001A),
    ("右ひざ", [-1.0, 5.5, 0.0], 9, 0x001A),
    ("右足首", [-1.0, 1.0, 0.0], 10, 0x001A),
    ("左足ＩＫ", [1.0, 1.0, 0.0], 0, 0x003E),
    ("右足ＩＫ", [-1.0, 1.0, 0.0], 0, 0x003E),
    ("左腕", [1.8, 14.2, 0.0], 2, 0x001A),
    ("左ひじ", [4.8, 14.2, 0.0], 14, 0x001A),
    ("左手首", [7.6, 14.2, 0.0], 15, 0x001A),
    ("右腕", [-1.8, 14.2, 0.0], 2, 0x001A),
    ("右ひじ", [-4.8, 14.2, 0.0], 17, 0x001A),
    ("右手首", [-7.6, 14.2, 0.0], 18, 0x001A),
    ("髪", [0.0, 17.5, 1.2], 4, 0x001A),
    ("髪先", [0.0, 13.0, 1.8], 20, 0x001A),
];

/// (ボーン, 終点ボーン, 太さ, 材質)
const SEGMENTS: &[(usize, usize, f32, usize)] = &[
    (2, 3, 2.2, 0),
    (5, 6, 2.0, 0),
    (3, 4, 0.6, 0),
    (6, 7, 0.8, 0),
    (7, 8, 0.7, 0),
    (9, 10, 0.8, 0),
    (10, 11, 0.7, 0),
    (14, 15, 0.6, 0),
    (15, 16, 0.5, 0),
    (17, 18, 0.6, 0),
    (18, 19, 0.5, 0),
    (20, 21, 0.9, 2),
];

/// 合成テストモデル（22 ボーン・IK・物理ボーン・表情モーフ「あ」付き）を PMX 2.0 で作る。
#[allow(clippy::type_complexity)]
pub fn test_figure_pmx() -> Vec<u8> {
    let mut verts: Vec<([f32; 3], [f32; 3], [f32; 2], i32)> = Vec::new();
    let mut mats: Vec<Vec<u32>> = vec![Vec::new(), Vec::new(), Vec::new()];
    let mut add_box = |center: Vec3, half: Vec3, bone: i32, mat: usize, verts: &mut Vec<_>| {
        // 6 面 × 4 頂点（面ごとに法線を持たせる）
        let faces = [
            (Vec3::X, Vec3::Y, Vec3::Z),
            (-Vec3::X, Vec3::Y, -Vec3::Z),
            (Vec3::Y, Vec3::Z, Vec3::X),
            (-Vec3::Y, Vec3::Z, -Vec3::X),
            (Vec3::Z, Vec3::Y, -Vec3::X),
            (-Vec3::Z, Vec3::Y, Vec3::X),
        ];
        for (n, u, v) in faces {
            let base = verts.len() as u32;
            for (a, b) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                let p = center + (n + u * a + v * b) * half;
                verts.push((
                    p.to_array(),
                    n.to_array(),
                    [(a + 1.0) * 0.5, (b + 1.0) * 0.5],
                    bone,
                ));
            }
            // MMD（左手系・時計回りが表）: 数値上の外積 (b-a)×(c-a) が外向きになる順
            mats[mat].extend([base, base + 1, base + 2, base, base + 2, base + 3]);
        }
    };
    for &(b, e, w, m) in SEGMENTS {
        let (p0, p1) = (Vec3::from(BONES[b].1), Vec3::from(BONES[e].1));
        let c = (p0 + p1) * 0.5;
        let d = (p1 - p0).abs() * 0.5;
        let half = Vec3::new(d.x.max(w * 0.5), d.y.max(w * 0.5), d.z.max(w * 0.5));
        add_box(c, half, b as i32, m, &mut verts);
    }
    let head_start = verts.len();
    add_box(
        Vec3::new(0.0, 18.0, 0.0),
        Vec3::splat(1.6),
        4,
        1,
        &mut verts,
    );
    let head_end = verts.len();

    let mut o = Vec::new();
    o.extend(b"PMX ");
    f(&mut o, &[2.0]);
    o.push(8);
    o.extend([1, 0, 4, 4, 4, 4, 4, 4]);
    text(&mut o, "テスト人形");
    text(&mut o, "Lucid Stage test figure");
    text(&mut o, "Lucid Stage 検証用の合成モデル（自由に使用可）");
    text(&mut o, "");
    i(&mut o, verts.len() as i32);
    for (p, n, uv, b) in &verts {
        f(&mut o, p);
        f(&mut o, n);
        f(&mut o, uv);
        o.push(0);
        i(&mut o, *b);
        f(&mut o, &[1.0]);
    }
    let total: usize = mats.iter().map(Vec::len).sum();
    i(&mut o, total as i32);
    for m in &mats {
        m.iter().for_each(|&x| i(&mut o, x as i32));
    }
    i(&mut o, 0); // テクスチャ無し
    i(&mut o, mats.len() as i32);
    let colors = [
        [0.85, 0.9, 0.95, 1.0],
        [0.95, 0.85, 0.8, 1.0],
        [0.2, 0.8, 0.75, 1.0],
    ];
    for (k, m) in mats.iter().enumerate() {
        text(&mut o, ["体", "顔", "髪"][k]);
        text(&mut o, ["body", "face", "hair"][k]);
        f(&mut o, &colors[k]);
        f(&mut o, &[0.2, 0.2, 0.2, 8.0]);
        let c = colors[k];
        f(&mut o, &[c[0] * 0.5, c[1] * 0.5, c[2] * 0.5]);
        o.push(0x02 | 0x04 | 0x08 | 0x10);
        f(&mut o, &[0.05, 0.05, 0.08, 1.0, 1.0]);
        i(&mut o, -1);
        i(&mut o, -1);
        o.push(0);
        o.push(1);
        o.push(k as u8);
        text(&mut o, "");
        i(&mut o, m.len() as i32);
    }
    i(&mut o, BONES.len() as i32);
    for (k, &(name, p, parent, flags)) in BONES.iter().enumerate() {
        text(&mut o, name);
        text(&mut o, "");
        f(&mut o, &p);
        i(&mut o, parent);
        i(&mut o, 0);
        o.extend(flags.to_le_bytes());
        f(&mut o, &[0.0, 1.0, 0.0]);
        if flags & 0x0020 != 0 {
            let (target, knee, leg) = if k == 12 { (8, 7, 6) } else { (11, 10, 9) };
            i(&mut o, target);
            i(&mut o, 40);
            f(&mut o, &[2.0]);
            i(&mut o, 2);
            i(&mut o, knee);
            o.push(1);
            f(
                &mut o,
                &[
                    (-180.0f32).to_radians(),
                    0.0,
                    0.0,
                    (-0.5f32).to_radians(),
                    0.0,
                    0.0,
                ],
            );
            i(&mut o, leg);
            o.push(0);
        }
    }
    // 表情「あ」: 顔の前面を下へ伸ばす
    i(&mut o, 1);
    text(&mut o, "あ");
    text(&mut o, "a");
    o.push(3);
    o.push(1);
    let front: Vec<usize> = (head_start..head_end)
        .filter(|&v| verts[v].0[2] < -1.0 && verts[v].0[1] < 18.0)
        .collect();
    i(&mut o, front.len() as i32);
    for v in front {
        i(&mut o, v as i32);
        f(&mut o, &[0.0, -0.8, 0.0]);
    }
    i(&mut o, 0); // 表示枠
    // 剛体: 髪を物理にする
    i(&mut o, 1);
    text(&mut o, "髪");
    text(&mut o, "");
    i(&mut o, 20);
    o.push(1);
    o.extend(0u16.to_le_bytes());
    o.push(2);
    f(
        &mut o,
        &[
            0.5, 2.0, 0.0, 0.0, 15.0, 1.5, 0.0, 0.0, 0.0, 1.0, 0.5, 0.5, 0.0, 0.5,
        ],
    );
    o.push(1);
    i(&mut o, 0); // ジョイント
    o
}

fn sjis_fixed(s: &str, n: usize) -> Vec<u8> {
    let (b, _, _) = encoding_rs::SHIFT_JIS.encode(s);
    let mut v = b.into_owned();
    v.truncate(n);
    v.resize(n, 0);
    v
}

/// モーション VMD（ボーン・表情のみ）を書き出す。
pub fn encode_vmd_motion(m: &VmdMotion) -> Vec<u8> {
    let mut o = Vec::new();
    let mut h = b"Vocaloid Motion Data 0002".to_vec();
    h.resize(30, 0);
    o.extend(h);
    o.extend(sjis_fixed(&m.model_name, 20));
    let bones: Vec<_> = m
        .bones
        .iter()
        .flat_map(|(n, ks)| ks.iter().map(move |k| (n, k)))
        .collect();
    i(&mut o, bones.len() as i32);
    for (name, k) in bones {
        o.extend(sjis_fixed(name, 15));
        i(&mut o, k.frame as i32);
        f(&mut o, &k.translation.to_array());
        f(&mut o, &k.rotation.to_array());
        let mut ip = [0u8; 64];
        for (c, cp) in k.curves.iter().enumerate() {
            ip[c] = cp.x1;
            ip[c + 4] = cp.y1;
            ip[c + 8] = cp.x2;
            ip[c + 12] = cp.y2;
        }
        o.extend(ip);
    }
    let morphs: Vec<_> = m
        .morphs
        .iter()
        .flat_map(|(n, ks)| ks.iter().map(move |k| (n, k)))
        .collect();
    i(&mut o, morphs.len() as i32);
    for (name, k) in morphs {
        o.extend(sjis_fixed(name, 15));
        i(&mut o, k.frame as i32);
        f(&mut o, &[k.weight]);
    }
    for _ in 0..4 {
        i(&mut o, 0); // カメラ・照明・セルフ影・IK
    }
    o
}

/// 合成モデル用の検証ダンス（8 秒、足 IK の足踏み・腕振り・うなずき・口パク）。
pub fn test_dance_motion() -> VmdMotion {
    test_dance_motion_beats(16)
}

/// 120 BPM で `beats` 拍ぶんの検証ダンス。
pub fn test_dance_motion_beats(beats: u32) -> VmdMotion {
    let ease = BezierControlPoints {
        x1: 20,
        y1: 20,
        x2: 107,
        y2: 107,
    };
    let curves = [ease; 4];
    let mut m = VmdMotion {
        model_name: "テスト人形".into(),
        ..Default::default()
    };
    let mut key = |name: &str, frame: u32, t: Vec3, r: Quat| {
        m.bones.entry(name.into()).or_default().push(BoneKey {
            frame,
            translation: t,
            rotation: r,
            curves,
        });
    };
    let rot = |x: f32, y: f32, z: f32| {
        Quat::from_euler(
            EulerRot::YXZ,
            y.to_radians(),
            x.to_radians(),
            z.to_radians(),
        )
    };
    for beat in 0..=beats {
        let fr = beat * 15;
        let odd = beat % 2 == 1;
        let s = if odd { 1.0 } else { -1.0 };
        key(
            "センター",
            fr,
            Vec3::new(s * 0.6, if odd { -0.8 } else { 0.0 }, 0.0),
            rot(0.0, s * 10.0, 0.0),
        );
        key(
            "左足ＩＫ",
            fr,
            Vec3::new(
                0.0,
                if odd { 2.0 } else { 0.0 },
                if odd { -1.5 } else { 0.0 },
            ),
            Quat::IDENTITY,
        );
        key(
            "右足ＩＫ",
            fr,
            Vec3::new(
                0.0,
                if odd { 0.0 } else { 2.0 },
                if odd { 0.0 } else { -1.5 },
            ),
            Quat::IDENTITY,
        );
        key("左腕", fr, Vec3::ZERO, rot(0.0, s * 20.0, 35.0 + s * 25.0));
        key("右腕", fr, Vec3::ZERO, rot(0.0, s * 20.0, -35.0 + s * 25.0));
        key(
            "左ひじ",
            fr,
            Vec3::ZERO,
            rot(0.0, if odd { -60.0 } else { -10.0 }, 0.0),
        );
        key(
            "右ひじ",
            fr,
            Vec3::ZERO,
            rot(0.0, if odd { 10.0 } else { 60.0 }, 0.0),
        );
        key("頭", fr, Vec3::ZERO, rot(s * 8.0, 0.0, s * 6.0));
        key("上半身", fr, Vec3::ZERO, rot(5.0, -s * 12.0, 0.0));
        m.morphs.entry("あ".into()).or_default().push(MorphKey {
            frame: fr,
            weight: if odd { 1.0 } else { 0.0 },
        });
    }
    m
}
