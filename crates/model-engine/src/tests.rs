use glam::Vec3;

use crate::motion::eval_bone;
use crate::writer::{encode_vmd_motion, test_dance_motion, test_figure_pmx};
use crate::{Animator, parse_pmx, parse_vmd_motion};

fn figure() -> crate::PmxModel {
    parse_pmx(&test_figure_pmx()).expect("test figure parses")
}

#[test]
fn pmx_figure_roundtrip() {
    let m = figure();
    assert_eq!(m.bones.len(), 22);
    assert_eq!(m.materials.len(), 3);
    assert_eq!(m.indices.len() % 3, 0);
    let used: u32 = m.materials.iter().map(|x| x.index_count).sum();
    assert_eq!(used as usize, m.indices.len());
    assert!(m.bones[12].ik.is_some());
    assert_eq!(m.morph_index("あ"), Some(0));
    assert_eq!(m.rigid_bodies.len(), 1);
}

#[test]
fn rejects_truncated_pmx_without_panic() {
    let data = test_figure_pmx();
    for cut in [0, 3, 10, 40, data.len() / 3, data.len() / 2] {
        assert!(parse_pmx(&data[..cut]).is_err(), "cut at {cut}");
    }
    let mut bad = data.clone();
    bad[0] = b'X';
    assert!(parse_pmx(&bad).is_err());
}

#[test]
fn motion_vmd_roundtrip() {
    let m = test_dance_motion();
    let back = parse_vmd_motion(&encode_vmd_motion(&m)).unwrap();
    assert_eq!(back.model_name, m.model_name);
    assert_eq!(back.bones.len(), m.bones.len());
    for (name, keys) in &m.bones {
        let b = &back.bones[name];
        assert_eq!(b.len(), keys.len());
        for f in [0.0, 7.5, 31.0, 120.0] {
            let (t0, r0) = eval_bone(keys, f);
            let (t1, r1) = eval_bone(b, f);
            assert!((t0 - t1).length() < 1e-5);
            assert!(r0.dot(r1).abs() > 0.99999);
        }
    }
    assert_eq!(back.last_frame(), 240);
}

#[test]
fn rest_pose_without_motion_is_identity() {
    let m = figure();
    let mut a = Animator::new(&m, &Default::default());
    let out = a.evaluate(0.0);
    for s in out.skin {
        assert!(s.abs_diff_eq(glam::Mat4::IDENTITY, 1e-5));
    }
}

#[test]
fn foot_ik_reaches_target() {
    let m = figure();
    let motion = test_dance_motion();
    let mut a = Animator::new(&m, &motion);
    for frame in [15.0, 45.0] {
        a.evaluate(frame);
        let ankle = a.bone_global(8).w_axis.truncate();
        let ik = a.bone_global(12).w_axis.truncate();
        assert!(
            (ankle - ik).length() < 0.05,
            "frame {frame}: ankle {ankle} ik {ik}"
        );
        // 膝は前（MMD の -Z 側）へ曲がる
        let knee = a.bone_global(7).w_axis.truncate();
        assert!(
            knee.z < ankle.z.max(ik.z) + 0.01,
            "knee bends backward: {knee}"
        );
    }
}

#[test]
fn vertex_morph_moves_mouth() {
    let m = figure();
    let motion = test_dance_motion();
    let mut a = Animator::new(&m, &motion);
    let base: Vec<Vec3> = m.vertices.iter().map(|v| v.position).collect();
    let out = a.evaluate(15.0);
    assert!(out.positions_changed);
    let moved = out
        .positions
        .iter()
        .zip(&base)
        .filter(|(p, b)| (**p - **b).length() > 0.5)
        .count();
    assert!(moved > 0);
}

#[test]
fn physics_bone_stays_bounded() {
    let m = figure();
    let motion = test_dance_motion();
    let mut a = Animator::new(&m, &motion);
    for f in 0..240 {
        a.evaluate(f as f64);
        let hair = a.bone_global(20);
        let head = a.bone_global(4);
        // 髪の付け根は頭に付いたまま、角度のずれは上限以内
        let rel = head.inverse() * hair;
        let (_, r, _) = rel.to_scale_rotation_translation();
        assert!(
            r.angle_between(glam::Quat::IDENTITY) <= a.physics.max_angle + 0.05,
            "frame {f}"
        );
        assert!(hair.w_axis.truncate().is_finite());
    }
}

#[test]
fn physics_hair_swings_with_motion() {
    let m = figure();
    let motion = test_dance_motion();
    let mut a = Animator::new(&m, &motion);
    let mut max_dev = 0.0f32;
    for f in 0..240 {
        a.evaluate(f as f64);
        let rel = a.bone_global(4).inverse() * a.bone_global(20);
        let (_, r, _) = rel.to_scale_rotation_translation();
        max_dev = max_dev.max(r.angle_between(glam::Quat::IDENTITY));
    }
    // 頭が動くと髪は慣性で遅れてなびく
    assert!(max_dev > 0.1, "hair barely moved: {max_dev}");
}
