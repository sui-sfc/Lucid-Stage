//! 歌詞をどのビルのどの面に貼るかを決める（GPU 非依存）。
//!
//! カメラ正面寄りで、画面の中に収まり、中央セーフゾーン（モデルの画面範囲）に重ならない面を選ぶ。

use glam::{Mat4, Vec3, Vec4};

use super::city::CityLayout;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LyricPlacement {
    pub building: usize,
    pub face: usize,
    pub vertical: bool,
    /// 面の中心から横方向へのずらし量（ワールド単位）。モデルを避けて左右に寄せる
    pub offset: f32,
}

fn project(view_proj: Mat4, p: Vec3, w: f32, h: f32) -> Option<(f32, f32)> {
    let c = view_proj * Vec4::from((p, 1.0));
    (c.w > 1e-3).then(|| ((c.x / c.w * 0.5 + 0.5) * w, (0.5 - c.y / c.w * 0.5) * h))
}

/// 外接箱の 8 隅を画面へ投影した範囲（画素, x0 y0 x1 y1）。
pub fn model_screen_rect(
    view_proj: Mat4,
    lo: Vec3,
    hi: Vec3,
    width: u32,
    height: u32,
) -> Option<[f32; 4]> {
    let mut r = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    let mut any = false;
    for i in 0..8 {
        let p = Vec3::new(
            if i & 1 == 0 { lo.x } else { hi.x },
            if i & 2 == 0 { lo.y } else { hi.y },
            if i & 4 == 0 { lo.z } else { hi.z },
        );
        if let Some((x, y)) = project(view_proj, p, width as f32, height as f32) {
            any = true;
            r = [r[0].min(x), r[1].min(y), r[2].max(x), r[3].max(y)];
        }
    }
    any.then_some(r)
}

/// `eye` から `p` までの間を他のビルが遮っていないか（`skip` は貼る先のビル）。
pub fn visible_from(layout: &CityLayout, eye: Vec3, p: Vec3, skip: usize) -> bool {
    let d = p - eye;
    let inv = Vec3::ONE / Vec3::new(nz(d.x), nz(d.y), nz(d.z));
    layout.buildings.iter().enumerate().all(|(i, b)| {
        if i == skip {
            return true;
        }
        let lo = Vec3::new(b.center.x - b.half.x, 0.0, b.center.y - b.half.y);
        let hi = Vec3::new(b.center.x + b.half.x, b.height, b.center.y + b.half.y);
        let t0 = (lo - eye) * inv;
        let t1 = (hi - eye) * inv;
        let tmin = t0.min(t1).max_element();
        let tmax = t0.max(t1).min_element();
        !(tmax >= tmin.max(0.0) && tmin < 0.98)
    })
}

fn nz(v: f32) -> f32 {
    if v.abs() < 1e-6 { 1e-6 } else { v }
}

fn overlaps(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// 歌詞の板の 4 隅（左上・右上・右下・左下）。`text_h` は横書きの文字の高さ（縦書きは文字の幅）。
///
/// 高さ方向は、板全体が画面に収まり、画面の上 1/3 付近に来る位置を面の上から探す。
pub fn lyric_corners(
    layout: &CityLayout,
    p: LyricPlacement,
    aspect: f32,
    text_h: f32,
    view_proj: Mat4,
    width: u32,
    height: u32,
) -> [Vec3; 4] {
    let b = &layout.buildings[p.building];
    let (center, n, right, face_w) = b.faces()[p.face];
    let center = center + right * p.offset;
    let (mut w, mut h) = if p.vertical {
        (text_h, text_h / aspect.max(1e-3))
    } else {
        (text_h * aspect, text_h)
    };
    // 面からはみ出さないよう縮める
    let avail = (face_w * 0.5 - p.offset.abs()) * 1.8;
    let k = (avail.max(face_w * 0.2) / w)
        .min(b.height * 0.8 / h)
        .min(1.0);
    w *= k;
    h *= k;
    let (rx, up) = (right * (w * 0.5), Vec3::Y * (h * 0.5));
    let quad = |cy: f32| {
        let c = Vec3::new(center.x, cy, center.z) + n * 1.5;
        [c - rx + up, c + rx + up, c + rx - up, c - rx - up]
    };
    let (lo, hi) = (h * 0.5 + 8.0, (b.height - h * 0.5 - 8.0).max(h * 0.5 + 8.0));
    let (sw, sh) = (width as f32, height as f32);
    let mut best = (f32::MAX, lo);
    for i in 0..=32 {
        let cy = lo + (hi - lo) * i as f32 / 32.0;
        let pts: Vec<_> = quad(cy)
            .iter()
            .filter_map(|&c| project(view_proj, c, sw, sh))
            .collect();
        if pts.len() < 4 {
            continue;
        }
        let out: f32 = pts
            .iter()
            .map(|&(x, y)| {
                (0.03 * sw - x).max(0.0)
                    + (x - 0.97 * sw).max(0.0)
                    + (0.04 * sh - y).max(0.0)
                    + (y - 0.96 * sh).max(0.0)
            })
            .sum();
        let mid = pts.iter().map(|p| p.1).sum::<f32>() / 4.0;
        let target = if p.vertical { 0.42 } else { 0.3 };
        let score = out * 10.0 + (mid - target * sh).abs();
        if score < best.0 {
            best = (score, cy);
        }
    }
    quad(best.1)
}

/// 面の中心線上で、画面の上 1/3 付近に映る点（ワールド座標と画面座標）。
pub fn face_probe(
    layout: &CityLayout,
    view_proj: Mat4,
    building: usize,
    face: usize,
    offset: f32,
    width: u32,
    height: u32,
) -> Option<(Vec3, f32, f32)> {
    let b = &layout.buildings[building];
    let (c, n, right, _) = b.faces()[face];
    let c = c + right * offset;
    let (w, h) = (width as f32, height as f32);
    let top = (b.height * 0.85).max(12.0);
    (0..16)
        .filter_map(|k| {
            let p = Vec3::new(c.x, 10.0 + (top - 10.0) * k as f32 / 15.0, c.z) + n * 2.0;
            project(view_proj, p, w, h).map(|(x, y)| (p, x, y))
        })
        .min_by(|a, b| (a.2 - 0.3 * h).abs().total_cmp(&(b.2 - 0.3 * h).abs()))
}

/// 歌詞を貼る面を選ぶ。`avoid` は避ける画面範囲（中央セーフゾーン）。
#[allow(clippy::too_many_arguments)]
pub fn place_lyric(
    layout: &CityLayout,
    view_proj: Mat4,
    eye: Vec3,
    forward: Vec3,
    width: u32,
    height: u32,
    avoid: Option<[f32; 4]>,
    text: &str,
) -> Option<LyricPlacement> {
    // 縦書きは日本語が主で短い行だけ。横書きは段に分けたときの最長の段で幅を見積もる
    let chars = text.chars().filter(|c| *c != '\n').count();
    let cjk =
        chars <= 12 && text.chars().filter(|c| (*c as u32) >= 0x3000).count() * 10 >= chars * 6;
    let rows = text.split('\n').count().max(1) as f32;
    let longest = text
        .split('\n')
        .map(|r| r.chars().count())
        .max()
        .unwrap_or(0);
    let (w, h) = (width as f32, height as f32);
    let mut best: Option<(f32, LyricPlacement)> = None;
    for (bi, b) in layout.buildings.iter().enumerate() {
        let to = Vec3::new(b.center.x, 0.0, b.center.y) - Vec3::new(eye.x, 0.0, eye.z);
        let dist = to.length();
        if !(150.0..2600.0).contains(&dist)
            || to
                .normalize_or_zero()
                .dot(Vec3::new(forward.x, 0.0, forward.z).normalize_or_zero())
                < 0.5
        {
            continue;
        }
        for (fi, (center, n, _, face_w)) in b.faces().into_iter().enumerate() {
            let to_eye = (eye - center).normalize_or_zero();
            let frontal = n.dot(to_eye);
            if frontal < 0.45 || face_w < 60.0 {
                continue;
            }
            // 縦書きは、ビルの足元が画面の下半分に見えていて縦に長く置ける余地があるときだけ
            let base_y = project(
                view_proj,
                center - Vec3::Y * (b.height * 0.5 - 10.0) + n * 2.0,
                w,
                h,
            )
            .map_or(0.0, |p| p.1);
            let vertical = b.height / face_w > 2.2 && cjk && base_y > 0.55 * h;
            for frac in [0.0f32, -0.28, 0.28] {
                let offset = frac * face_w;
                let Some((probe, sx, sy)) =
                    face_probe(layout, view_proj, bi, fi, offset, width, height)
                else {
                    continue;
                };
                if !(0.15 * w..0.85 * w).contains(&sx) || !(0.08 * h..0.6 * h).contains(&sy) {
                    continue;
                }
                let half = if vertical { 0.04 * w } else { 0.12 * w };
                let rect = [
                    sx - half,
                    sy - 0.06 * h * rows,
                    sx + half,
                    sy + if vertical { 0.25 * h } else { 0.06 * h * rows },
                ];
                if avoid
                    .is_some_and(|a| overlaps(rect, [a[0] - 0.03 * w, a[1], a[2] + 0.03 * w, a[3]]))
                {
                    continue;
                }
                // 面の画面上の幅に、6.5% の高さの文字が収まるか
                let (_, _, right, _) = b.faces()[fi];
                let span = face_w * 0.5 - offset.abs();
                let px_w = match (
                    project(view_proj, probe - right * span, w, h),
                    project(view_proj, probe + right * span, w, h),
                ) {
                    (Some(a), Some(c)) => (a.0 - c.0).abs() * 0.9,
                    _ => continue,
                };
                let need = if vertical {
                    0.07 * h
                } else {
                    0.065 * h * longest as f32 * 0.95
                };
                let fit = (px_w / need).min(1.0);
                if fit < 0.45 || !visible_from(layout, eye, probe, bi) {
                    continue;
                }
                // 正面ほど・画面の中央寄りほど・近すぎず遠すぎないほど良い。面の中央を少し優先
                let center_bias = 1.0 - ((sx / w - 0.5).abs() * 0.6);
                let dist_bias = 1.0 - ((dist - 700.0).abs() / 2000.0).min(0.8);
                let score =
                    frontal * center_bias * dist_bias * fit * fit * (1.0 - frac.abs() * 0.3);
                if best.is_none_or(|(s, _)| score > s) {
                    best = Some((
                        score,
                        LyricPlacement {
                            building: bi,
                            face: fi,
                            vertical,
                            offset,
                        },
                    ));
                }
            }
        }
    }
    best.map(|(_, p)| p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stage::city::Building;
    use glam::Vec2;

    fn cam() -> (Mat4, Vec3, Vec3) {
        let eye = Vec3::new(0.0, 15.0, 60.0);
        let target = Vec3::new(0.0, 12.0, 0.0);
        let view = Mat4::look_at_rh(eye, target, Vec3::Y);
        let proj = Mat4::perspective_rh(30f32.to_radians(), 16.0 / 9.0, 0.5, 10000.0);
        (proj * view, eye, (target - eye).normalize())
    }

    #[test]
    fn picks_a_building_facing_the_camera_outside_the_model() {
        let layout = CityLayout {
            buildings: vec![
                Building {
                    center: Vec2::new(-300.0, -900.0),
                    half: Vec2::new(90.0, 60.0),
                    height: 300.0,
                    seed: 0.1,
                    tint: 0.0,
                },
                Building {
                    center: Vec2::new(0.0, -700.0),
                    half: Vec2::new(90.0, 60.0),
                    height: 300.0,
                    seed: 0.2,
                    tint: 0.0,
                },
            ],
            plaza_radius: 260.0,
        };
        let (vp, eye, fwd) = cam();
        let model = model_screen_rect(
            vp,
            Vec3::new(-6.0, 0.0, -4.0),
            Vec3::new(6.0, 22.0, 4.0),
            1920,
            1080,
        )
        .unwrap();
        let p = place_lyric(&layout, vp, eye, fwd, 1920, 1080, Some(model), "光の街")
            .expect("placement");
        // 正面の面 (+Z) で、モデルの真後ろではない方
        assert_eq!(p.face, 2);
        let corners = lyric_corners(&layout, p, 5.0, 80.0, vp, 1920, 1080);
        assert!(
            (corners[0] - corners[1]).length() > 50.0,
            "{p:?} {corners:?}"
        );
        assert!(corners.iter().all(|c| c.z > -840.0));
    }
}
