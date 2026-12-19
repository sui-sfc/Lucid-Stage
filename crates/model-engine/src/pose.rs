//! スケルトンの姿勢評価: キーフレーム → ボーンモーフ → 付与 → IK (CCD) → 簡易物理 → スキニング行列。
//!
//! すべて MMD 座標（左手系）のまま計算する。MMD の変形順（物理前/後・変形階層・ボーン番号）に従う。

use glam::{EulerRot, Mat4, Quat, Vec3};

use crate::motion::{BoneKey, VmdMotion, eval_bone, eval_morph, ik_enabled};
use crate::pmx::{MorphKind, PmxModel, RigidMode, bone_flags};

/// 簡易物理（髪・スカートなどの揺れ）の設定。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhysicsConfig {
    pub enabled: bool,
    /// バネの強さ（大きいほど元の姿勢へ早く戻る）
    pub stiffness: f32,
    /// 減衰（大きいほど揺れが早く収まる）
    pub damping: f32,
    /// 元の姿勢からずれてよい最大角（ラジアン）。めり込み・暴れを抑える
    pub max_angle: f32,
    /// 体の剛体（脚・腰など）との衝突。スカートや髪が体を貫通しないように押し出す
    pub collisions: bool,
}

impl Default for PhysicsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            stiffness: 120.0,
            damping: 14.0,
            max_angle: 0.45,
            collisions: true,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct BoneState {
    anim_t: Vec3,
    anim_r: Quat,
    ik_r: Quat,
    append_t: Vec3,
    append_r: Quat,
    local: Mat4,
    global: Mat4,
}

impl Default for BoneState {
    fn default() -> Self {
        Self {
            anim_t: Vec3::ZERO,
            anim_r: Quat::IDENTITY,
            ik_r: Quat::IDENTITY,
            append_t: Vec3::ZERO,
            append_r: Quat::IDENTITY,
            local: Mat4::IDENTITY,
            global: Mat4::IDENTITY,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Spring {
    rot: Quat,
    vel: Vec3,
}

/// 1 フレーム分の評価結果。
pub struct PoseOutput<'a> {
    /// ボーンごとのスキニング行列（global × 初期姿勢の逆行列）
    pub skin: &'a [Mat4],
    /// 頂点モーフを適用した頂点位置
    pub positions: &'a [Vec3],
    /// モーフを適用したか（false のときは前回と同じ位置）
    pub positions_changed: bool,
}

/// モデルとモーションを結びつけ、任意のフレームの姿勢を評価する。
pub struct Animator {
    model_bones: Vec<crate::pmx::Bone>,
    rest: Vec<Vec3>,
    bone_tracks: Vec<Option<Vec<BoneKey>>>,
    morph_tracks: Vec<Option<Vec<crate::motion::MorphKey>>>,
    morphs: Vec<MorphKind>,
    ik_keys: Vec<crate::motion::IkKey>,
    order_pre: Vec<usize>,
    order_post: Vec<usize>,
    physics_bone: Vec<bool>,
    /// 物理ボーンの子孫（物理の後で位置を付け直す）
    physics_child: Vec<bool>,
    state: Vec<BoneState>,
    skin: Vec<Mat4>,
    base_positions: Vec<Vec3>,
    positions: Vec<Vec3>,
    morph_weights: Vec<f32>,
    last_morph_weights: Vec<f32>,
    springs: Vec<Option<Spring>>,
    colliders: Vec<crate::collision::Body>,
    collider_world: Vec<Mat4>,
    dynamic_bodies: Vec<Option<crate::collision::Body>>,
    last_frame: Option<f64>,
    last_changed: bool,
    pub physics: PhysicsConfig,
    /// モーションに無いボーン名の数（読み込み時の診断用）
    pub unmatched_tracks: usize,
}

impl Animator {
    pub fn new(model: &PmxModel, motion: &VmdMotion) -> Self {
        let n = model.bones.len();
        let mut matched = 0;
        let bone_tracks: Vec<_> = model
            .bones
            .iter()
            .map(|b| {
                let t = motion.bones.get(&b.name).cloned();
                matched += t.is_some() as usize;
                t
            })
            .collect();
        let morph_tracks = model
            .morphs
            .iter()
            .map(|m| motion.morphs.get(&m.name).cloned())
            .collect();

        let mut idx: Vec<usize> = (0..n).collect();
        idx.sort_by_key(|&i| (model.bones[i].layer, i));
        let (order_post, order_pre): (Vec<_>, Vec<_>) = idx
            .into_iter()
            .partition(|&i| model.bones[i].has(bone_flags::AFTER_PHYSICS));

        let mut physics_bone = vec![false; n];
        for rb in &model.rigid_bodies {
            if rb.mode != RigidMode::FollowBone && rb.bone >= 0 && (rb.bone as usize) < n {
                physics_bone[rb.bone as usize] = true;
            }
        }

        let mut physics_child = vec![false; n];
        for i in 0..n {
            let mut p = model.bones[i].parent;
            let mut hops = 0;
            while p >= 0 && (p as usize) < n && hops < 256 {
                if physics_bone[p as usize] {
                    physics_child[i] = !physics_bone[i];
                    break;
                }
                p = model.bones[p as usize].parent;
                hops += 1;
            }
        }
        let base_positions: Vec<Vec3> = model.vertices.iter().map(|v| v.position).collect();
        let (colliders, dynamic_bodies) = crate::collision::build(model);
        Self {
            collider_world: vec![Mat4::IDENTITY; colliders.len()],
            colliders,
            dynamic_bodies,
            rest: model.bones.iter().map(|b| b.position).collect(),
            model_bones: model.bones.clone(),
            bone_tracks,
            morph_tracks,
            morphs: model.morphs.iter().map(|m| m.kind.clone()).collect(),
            ik_keys: motion.ik.clone(),
            order_pre,
            order_post,
            physics_bone,
            physics_child,
            state: vec![BoneState::default(); n],
            skin: vec![Mat4::IDENTITY; n],
            positions: base_positions.clone(),
            base_positions,
            morph_weights: vec![0.0; model.morphs.len()],
            last_morph_weights: vec![f32::NAN; model.morphs.len()],
            springs: vec![None; n],
            last_frame: None,
            last_changed: true,
            physics: PhysicsConfig::default(),
            unmatched_tracks: motion.bones.len().saturating_sub(matched),
        }
    }

    /// 物理の状態を捨てる（シーク時）。
    pub fn reset_physics(&mut self) {
        self.springs.iter_mut().for_each(|s| *s = None);
        self.last_frame = None;
    }

    /// 現在のボーンのワールド行列（MMD 座標）。
    pub fn bone_global(&self, i: usize) -> Mat4 {
        self.state[i].global
    }

    /// `frame`（30fps 基準の VMD フレーム、小数可）の姿勢を評価する。
    pub fn evaluate(&mut self, frame: f64) -> PoseOutput<'_> {
        let dt = match self.last_frame {
            Some(last) if frame > last && frame - last <= 3.0 => ((frame - last) / 30.0) as f32,
            _ => {
                self.reset_physics();
                0.0
            }
        };
        self.last_frame = Some(frame);

        // 1. キーフレーム
        for (i, s) in self.state.iter_mut().enumerate() {
            let (t, r) = self.bone_tracks[i]
                .as_deref()
                .map_or((Vec3::ZERO, Quat::IDENTITY), |k| eval_bone(k, frame));
            s.anim_t = t;
            s.anim_r = r;
            s.ik_r = Quat::IDENTITY;
        }

        // 2. モーフ（グループを展開し、ボーンモーフは姿勢に、頂点モーフは位置に足す）
        self.morph_weights.iter_mut().for_each(|w| *w = 0.0);
        for i in 0..self.morphs.len() {
            if let Some(k) = &self.morph_tracks[i] {
                let w = eval_morph(k, frame);
                self.add_morph(i, w, 0);
            }
        }
        let changed = self
            .morph_weights
            .iter()
            .zip(&self.last_morph_weights)
            .any(|(a, b)| a != b);
        if changed {
            self.positions.copy_from_slice(&self.base_positions);
            for (i, kind) in self.morphs.iter().enumerate() {
                let w = self.morph_weights[i];
                match kind {
                    MorphKind::Vertex(offsets) if w.abs() > 1e-6 => {
                        for &(v, d) in offsets {
                            if let Some(p) = self.positions.get_mut(v as usize) {
                                *p += d * w;
                            }
                        }
                    }
                    MorphKind::Bone(offsets) if w.abs() > 1e-6 => {
                        for &(b, t, r) in offsets {
                            if let Some(s) = self.state.get_mut(b as usize) {
                                s.anim_t += t * w;
                                s.anim_r *= Quat::IDENTITY.slerp(r, w);
                            }
                        }
                    }
                    _ => {}
                }
            }
            self.last_morph_weights.copy_from_slice(&self.morph_weights);
        } else {
            // ボーンモーフは位置が変わらなくても毎フレーム姿勢へ反映する
            for (i, kind) in self.morphs.iter().enumerate() {
                let w = self.morph_weights[i];
                if let MorphKind::Bone(offsets) = kind
                    && w.abs() > 1e-6
                {
                    for &(b, t, r) in offsets {
                        if let Some(s) = self.state.get_mut(b as usize) {
                            s.anim_t += t * w;
                            s.anim_r *= Quat::IDENTITY.slerp(r, w);
                        }
                    }
                }
            }
        }

        // 3. 物理前の変形（付与・IK）
        let pre = std::mem::take(&mut self.order_pre);
        self.deform(&pre, frame);
        for &i in &pre {
            self.update_global(i);
        }
        self.order_pre = pre;

        // 4. 簡易物理
        if self.physics.enabled {
            self.simulate(dt);
        }

        // 5. 物理後の変形
        let post = std::mem::take(&mut self.order_post);
        self.deform(&post, frame);
        self.order_post = post;

        for (i, s) in self.state.iter().enumerate() {
            self.skin[i] = s.global * Mat4::from_translation(-self.rest[i]);
        }
        self.last_changed = changed;
        PoseOutput {
            skin: &self.skin,
            positions: &self.positions,
            positions_changed: changed,
        }
    }

    /// 直前に評価した姿勢。
    pub fn output(&self) -> PoseOutput<'_> {
        PoseOutput {
            skin: &self.skin,
            positions: &self.positions,
            positions_changed: self.last_changed,
        }
    }

    /// 全ボーンのワールド位置（MMD 座標）。画面上のモデルの範囲を求めるのに使う。
    pub fn bone_positions(&self) -> impl Iterator<Item = Vec3> + '_ {
        self.state.iter().map(|s| s.global.w_axis.truncate())
    }

    /// 次の評価で頂点位置を必ず送り直させる（GPU 側を作り直したとき）。
    pub fn invalidate_positions(&mut self) {
        self.last_morph_weights
            .iter_mut()
            .for_each(|w| *w = f32::NAN);
    }

    fn add_morph(&mut self, i: usize, w: f32, depth: u8) {
        if depth > 4 || w.abs() < 1e-6 {
            return;
        }
        if let MorphKind::Group(children) = &self.morphs[i] {
            for (c, cw) in children.clone() {
                if c >= 0 && (c as usize) < self.morphs.len() {
                    self.add_morph(c as usize, w * cw, depth + 1);
                }
            }
        } else {
            self.morph_weights[i] += w;
        }
    }

    fn parent_global(&self, i: usize) -> Mat4 {
        let p = self.model_bones[i].parent;
        if p >= 0 && (p as usize) < self.state.len() {
            self.state[p as usize].global
        } else {
            Mat4::IDENTITY
        }
    }

    fn parent_rest(&self, i: usize) -> Vec3 {
        let p = self.model_bones[i].parent;
        if p >= 0 && (p as usize) < self.rest.len() {
            self.rest[p as usize]
        } else {
            Vec3::ZERO
        }
    }

    fn update_local(&mut self, i: usize) {
        let s = &self.state[i];
        let t = self.rest[i] - self.parent_rest(i) + s.anim_t + s.append_t;
        let r = s.ik_r * s.anim_r * s.append_r;
        self.state[i].local = Mat4::from_rotation_translation(r.normalize(), t);
    }

    fn update_global(&mut self, i: usize) {
        self.state[i].global = self.parent_global(i) * self.state[i].local;
    }

    fn deform(&mut self, order: &[usize], frame: f64) {
        for &i in order {
            self.update_append(i);
            self.update_local(i);
            self.update_global(i);
            if self.model_bones[i].ik.is_some()
                && ik_enabled(&self.ik_keys, frame, &self.model_bones[i].name)
            {
                self.solve_ik(i);
            }
        }
    }

    fn update_append(&mut self, i: usize) {
        let b = &self.model_bones[i];
        let Some((src, w)) = b.inherit else { return };
        if src < 0 || src as usize >= self.state.len() || src as usize == i {
            return;
        }
        let s = self.state[src as usize];
        let src_bone = &self.model_bones[src as usize];
        let local = b.has(bone_flags::INHERIT_LOCAL);
        if b.has(bone_flags::INHERIT_ROTATION) {
            let mut r = s.ik_r * s.anim_r;
            if !local && src_bone.inherit.is_some() {
                r *= s.append_r;
            }
            self.state[i].append_r = Quat::IDENTITY.slerp(r.normalize(), w);
        }
        if b.has(bone_flags::INHERIT_TRANSLATION) {
            let mut t = s.anim_t;
            if !local && src_bone.inherit.is_some() {
                t += s.append_t;
            }
            self.state[i].append_t = t * w;
        }
    }

    /// CCD 法の IK。リンクの回転制限は XYZ オイラーで丸める。
    fn solve_ik(&mut self, ik_bone: usize) {
        let ik = self.model_bones[ik_bone].ik.clone().expect("ik bone");
        let n = self.state.len();
        if ik.target < 0 || ik.target as usize >= n {
            return;
        }
        let target = ik.target as usize;
        let links: Vec<_> = ik
            .links
            .iter()
            .filter(|l| l.bone >= 0 && (l.bone as usize) < n)
            .cloned()
            .collect();
        if links.is_empty() {
            return;
        }
        // リンクの付け根から先端までの更新経路（先端→根元の親を辿る）
        let root = links.last().map(|l| l.bone as usize).unwrap_or(target);
        let mut chain = vec![target];
        let mut c = target;
        while c != root {
            let p = self.model_bones[c].parent;
            if p < 0 || p as usize >= n || chain.len() > 64 {
                break;
            }
            c = p as usize;
            chain.push(c);
        }
        chain.reverse();

        let goal = self.state[ik_bone].global.w_axis.truncate();
        for _ in 0..ik.loops.max(1) {
            for link in &links {
                let li = link.bone as usize;
                let inv = self.state[li].global.inverse();
                let to_target = inv.transform_point3(self.state[target].global.w_axis.truncate());
                let to_goal = inv.transform_point3(goal);
                let (v1, v2) = (to_target.normalize_or_zero(), to_goal.normalize_or_zero());
                if v1 == Vec3::ZERO || v2 == Vec3::ZERO {
                    continue;
                }
                let dot = v1.dot(v2).clamp(-1.0, 1.0);
                let mut angle = dot.acos();
                if angle < 1e-5 {
                    continue;
                }
                angle = angle.min(ik.limit_angle.max(1e-4));
                let axis = v1.cross(v2);
                if axis.length_squared() < 1e-12 {
                    continue;
                }
                let rot = Quat::from_axis_angle(axis.normalize(), angle);
                let s = self.state[li];
                let mut total = (s.ik_r * s.anim_r) * rot;
                if let Some((lo, hi)) = link.limits {
                    // 膝のように上限が 0 未満なら、伸び切った状態からでも曲がり始める
                    let (mut x, mut y, mut z) = total.normalize().to_euler(EulerRot::XYZ);
                    x = x.clamp(lo.x, hi.x);
                    y = y.clamp(lo.y, hi.y);
                    z = z.clamp(lo.z, hi.z);
                    total = Quat::from_euler(EulerRot::XYZ, x, y, z);
                }
                self.state[li].ik_r = (total * s.anim_r.inverse()).normalize();
                for &c in &chain {
                    self.update_local(c);
                    self.update_global(c);
                }
            }
            let err = (self.state[target].global.w_axis.truncate() - goal).length_squared();
            if err < 1e-8 {
                break;
            }
        }
    }

    /// 物理ボーンを、FK の姿勢へ戻るバネとして動かす。角度上限で破綻を防ぎ、
    /// 体の剛体にめり込んだら根元を中心に回して押し出す。
    fn simulate(&mut self, dt: f32) {
        let order = self.order_pre.clone();
        let cfg = self.physics;
        let collide = cfg.collisions && !self.colliders.is_empty();
        if collide {
            for (w, c) in self.collider_world.iter_mut().zip(&self.colliders) {
                *w = self.state[c.bone].global * c.offset;
            }
        }
        for i in order {
            if self.physics_child[i] {
                self.update_global(i);
                continue;
            }
            if !self.physics_bone[i] {
                continue;
            }
            // 親（物理で動いたかもしれない）基準での本来の姿勢
            let fk = self.parent_global(i) * self.state[i].local;
            let (_, target_rot, head) = fk.to_scale_rotation_translation();
            let spring = self.springs[i].get_or_insert(Spring {
                rot: target_rot,
                vel: Vec3::ZERO,
            });
            if dt > 0.0 {
                let err = (target_rot * spring.rot.inverse()).normalize();
                let err = if err.w < 0.0 { -err } else { err };
                let e = err.to_scaled_axis();
                let steps = (dt / (1.0 / 120.0)).ceil().max(1.0) as u32;
                let h = dt / steps as f32;
                let mut e = e;
                for _ in 0..steps {
                    spring.vel += (e * cfg.stiffness - spring.vel * cfg.damping) * h;
                    let d = Quat::from_scaled_axis(spring.vel * h);
                    spring.rot = (d * spring.rot).normalize();
                    let err = (target_rot * spring.rot.inverse()).normalize();
                    e = if err.w < 0.0 { -err } else { err }.to_scaled_axis();
                }
                let dev = e.length();
                if dev > cfg.max_angle {
                    // 上限を超えた分は本来の姿勢へ引き戻し、速度も弱める
                    let back = Quat::from_scaled_axis(e * (1.0 - cfg.max_angle / dev));
                    spring.rot = (back * spring.rot).normalize();
                    spring.vel *= 0.5;
                }
            } else {
                spring.rot = target_rot;
                spring.vel = Vec3::ZERO;
            }
            if collide && let Some(body) = &self.dynamic_bodies[i] {
                let fixed = crate::collision::resolve(
                    body,
                    spring.rot,
                    head,
                    &self.colliders,
                    &self.collider_world,
                );
                if fixed != spring.rot {
                    spring.rot = fixed;
                    spring.vel *= 0.5;
                }
            }
            self.state[i].global = Mat4::from_rotation_translation(spring.rot, head);
        }
    }
}
