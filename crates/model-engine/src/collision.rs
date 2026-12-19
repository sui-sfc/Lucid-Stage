//! 物理ボーン（髪・スカート）と体の剛体との衝突。
//!
//! PMX の「ボーン追従」剛体（脚・腰・胸など）を動かない当たり判定として使い、
//! 物理剛体（スカート・髪）がめり込んだら、そのボーンを根元を中心に回して押し出す。
//! 本物の剛体シミュレーション（ジョイント拘束・剛体同士の衝突）はしない。軽くて破綻しないことを優先する。

use glam::{EulerRot, Mat4, Quat, Vec3};

use crate::pmx::{PmxModel, RigidBody, RigidMode, RigidShape};

#[derive(Debug, Clone, Copy)]
pub(crate) enum Shape {
    Sphere {
        r: f32,
    },
    /// ローカル Y 軸方向の円柱部の半分の長さ `half` と半径 `r`
    Capsule {
        r: f32,
        half: f32,
    },
    Box {
        half: Vec3,
    },
}

/// ボーンに付いた剛体。`offset` はボーン（回転なし・頭の位置）から見た剛体の姿勢。
#[derive(Debug, Clone, Copy)]
pub(crate) struct Body {
    pub bone: usize,
    pub offset: Mat4,
    pub shape: Shape,
    pub group: u8,
    pub mask: u16,
}

impl Body {
    fn new(rb: &RigidBody, bone: usize, bone_rest: Vec3) -> Self {
        let rot = Quat::from_euler(EulerRot::YXZ, rb.rotation.y, rb.rotation.x, rb.rotation.z);
        let shape = match rb.shape {
            RigidShape::Sphere => Shape::Sphere {
                r: rb.size.x.max(0.01),
            },
            RigidShape::Capsule => Shape::Capsule {
                r: rb.size.x.max(0.01),
                half: rb.size.y.max(0.0) * 0.5,
            },
            RigidShape::Box => Shape::Box {
                half: rb.size.max(Vec3::splat(0.01)),
            },
        };
        Self {
            bone,
            offset: Mat4::from_rotation_translation(rot, rb.position - bone_rest),
            shape,
            group: rb.group.min(15),
            mask: rb.mask,
        }
    }

    /// 2 つの剛体が当たる設定か（両方の衝突マスクが相手のグループを含む）。
    pub fn collides_with(&self, other: &Body) -> bool {
        self.mask & (1 << other.group) != 0 && other.mask & (1 << self.group) != 0
    }

    /// 物理剛体を点列 + 半径で近似する（カプセル・箱は軸に沿って 3 点）。
    pub fn probes(&self, world: Mat4) -> ([Vec3; 3], f32) {
        let c = world.w_axis.truncate();
        let y = world.y_axis.truncate();
        match self.shape {
            Shape::Sphere { r } => ([c, c, c], r),
            Shape::Capsule { r, half } => ([c - y * half, c, c + y * half], r),
            Shape::Box { half } => {
                // いちばん長い軸に沿って並べ、残りの 2 軸の平均を半径にする
                let axes = [world.x_axis.truncate(), y, world.z_axis.truncate()];
                let h = half.to_array();
                let k = (0..3).max_by(|&a, &b| h[a].total_cmp(&h[b])).unwrap_or(1);
                let r = (h.iter().sum::<f32>() - h[k]) * 0.5;
                let a = axes[k] * (h[k] - r).max(0.0);
                ([c - a, c, c + a], r)
            }
        }
    }

    /// 点 `p`（半径 `pr`）がこの剛体にめり込んでいれば、押し出す向きと深さを返す。
    pub fn push_out(&self, world: Mat4, p: Vec3, pr: f32) -> Option<(Vec3, f32)> {
        let c = world.w_axis.truncate();
        let (closest, r) = match self.shape {
            Shape::Sphere { r } => (c, r),
            Shape::Capsule { r, half } => {
                let y = world.y_axis.truncate();
                let t = (p - c).dot(y).clamp(-half, half);
                (c + y * t, r)
            }
            Shape::Box { half } => {
                let inv = world.inverse();
                let lp = inv.transform_point3(p);
                let q = lp.clamp(-half, half);
                if q == lp {
                    // 箱の内側: いちばん近い面から外へ
                    let d = half - lp.abs();
                    let k = if d.x < d.y && d.x < d.z {
                        0
                    } else if d.y < d.z {
                        1
                    } else {
                        2
                    };
                    let mut n = Vec3::ZERO;
                    n[k] = lp[k].signum();
                    let n = world.transform_vector3(n).normalize_or_zero();
                    return Some((n, d[k] + pr));
                }
                (world.transform_point3(q), 0.0)
            }
        };
        let d = p - closest;
        let dist = d.length();
        let depth = r + pr - dist;
        if depth <= 0.0 {
            return None;
        }
        let n = if dist > 1e-5 {
            d / dist
        } else {
            // 中心と重なったら外側（モデルの中心から離れる向き）へ
            Vec3::new(p.x, 0.0, p.z).normalize_or(Vec3::Z)
        };
        Some((n, depth))
    }
}

/// モデルの剛体を、当たり判定（ボーン追従）と物理ボーンの剛体に分ける。
pub(crate) fn build(model: &PmxModel) -> (Vec<Body>, Vec<Option<Body>>) {
    let n = model.bones.len();
    let mut colliders = Vec::new();
    let mut dynamic = vec![None; n];
    for rb in &model.rigid_bodies {
        if rb.bone < 0 || rb.bone as usize >= n {
            continue;
        }
        let bone = rb.bone as usize;
        let body = Body::new(rb, bone, model.bones[bone].position);
        if rb.mode == RigidMode::FollowBone {
            colliders.push(body);
        } else if dynamic[bone].is_none() {
            dynamic[bone] = Some(body);
        }
    }
    (colliders, dynamic)
}

/// ボーンの回転 `rot`（根元 `head`）を、剛体が当たり判定から出るまで回す。補正した回転を返す。
pub(crate) fn resolve(
    body: &Body,
    rot: Quat,
    head: Vec3,
    colliders: &[Body],
    collider_world: &[Mat4],
) -> Quat {
    let mut rot = rot;
    for _ in 0..4 {
        let world = Mat4::from_rotation_translation(rot, head) * body.offset;
        let (probes, pr) = body.probes(world);
        let mut push = Vec3::ZERO;
        let mut at = Vec3::ZERO;
        let mut hits = 0.0;
        for (c, cw) in colliders.iter().zip(collider_world) {
            if !body.collides_with(c) {
                continue;
            }
            for &p in &probes {
                if let Some((n, depth)) = c.push_out(*cw, p, pr) {
                    push += n * depth;
                    at += p;
                    hits += 1.0;
                }
            }
        }
        if hits == 0.0 {
            break;
        }
        let at = at / hits;
        let push = push / hits;
        let from = at - head;
        let to = from + push;
        if from.length_squared() < 1e-8 || to.length_squared() < 1e-8 {
            break;
        }
        let q = Quat::from_rotation_arc(from.normalize(), to.normalize());
        rot = (q * rot).normalize();
    }
    rot
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capsule_pushes_point_out_sideways() {
        let leg = Body {
            bone: 0,
            offset: Mat4::IDENTITY,
            shape: Shape::Capsule { r: 1.0, half: 4.0 },
            group: 0,
            mask: 0xffff,
        };
        let (n, d) = leg
            .push_out(Mat4::IDENTITY, Vec3::new(0.5, 1.0, 0.0), 0.2)
            .unwrap();
        assert!((n - Vec3::X).length() < 1e-4);
        assert!((d - 0.7).abs() < 1e-4);
        assert!(
            leg.push_out(Mat4::IDENTITY, Vec3::new(2.0, 0.0, 0.0), 0.2)
                .is_none()
        );
    }

    #[test]
    fn skirt_bone_rotates_out_of_leg() {
        // 根元 (0,10,0) から下へ 4 伸びるスカート剛体。脚が前 (z=-1.5) から当たる
        let skirt = Body {
            bone: 1,
            offset: Mat4::from_translation(Vec3::new(0.0, -3.0, 0.0)),
            shape: Shape::Sphere { r: 0.8 },
            group: 1,
            mask: 0xffff,
        };
        let leg = Body {
            bone: 0,
            offset: Mat4::IDENTITY,
            shape: Shape::Capsule { r: 1.0, half: 3.0 },
            group: 0,
            mask: 0xffff,
        };
        let leg_world = Mat4::from_translation(Vec3::new(0.0, 7.0, -0.8));
        let head = Vec3::new(0.0, 10.0, 0.0);
        let rot = resolve(&skirt, Quat::IDENTITY, head, &[leg], &[leg_world]);
        let p = (Mat4::from_rotation_translation(rot, head) * skirt.offset)
            .w_axis
            .truncate();
        assert!(
            leg.push_out(leg_world, p, 0.8)
                .is_none_or(|(_, d)| d < 0.05)
        );
        assert!(p.z > 0.5, "pushed backward away from the leg: {p}");
    }

    #[test]
    fn non_colliding_groups_are_ignored() {
        let a = Body {
            bone: 0,
            offset: Mat4::IDENTITY,
            shape: Shape::Sphere { r: 1.0 },
            group: 2,
            mask: !(1 << 3),
        };
        let b = Body { group: 3, ..a };
        assert!(!a.collides_with(&b));
        assert!(a.collides_with(&Body { group: 4, ..a }));
    }
}
