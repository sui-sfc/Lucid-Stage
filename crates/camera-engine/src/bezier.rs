//! MMD 互換の三次ベジェ補間評価。
//!
//! P0 = (0, 0), P1 = (x1/127, y1/127), P2 = (x2/127, y2/127), P3 = (1, 1)
//! 入力 x ∈ [0, 1] に対して B_x(t) = x となる t を求め、B_y(t) を返す。

use vmd_core::BezierControlPoints;

const INV_127: f64 = 1.0 / 127.0;
const EPSILON: f64 = 1e-7;
const MAX_NEWTON_ITERS: usize = 8;
const MAX_BISECT_ITERS: usize = 32;

/// 1 次元三次ベジェ多項式 B(t; p1, p2) (p0 = 0, p3 = 1)。
#[inline]
fn cubic_bezier(t: f64, p1: f64, p2: f64) -> f64 {
    let u = 1.0 - t;
    let tt = t * t;
    let uu = u * u;
    3.0 * uu * t * p1 + 3.0 * u * tt * p2 + tt * t
}

/// B(t; p1, p2) の t に関する 1 階微分。
#[inline]
fn cubic_bezier_deriv(t: f64, p1: f64, p2: f64) -> f64 {
    let u = 1.0 - t;
    3.0 * u * u * p1 + 6.0 * u * t * (p2 - p1) + 3.0 * t * t * (1.0 - p2)
}

/// MMD のベジェ制御点から、入力 `x` (`0.0..=1.0`) に対応する補間値 `y` を計算する。
pub fn eval_mmd_bezier(cp: BezierControlPoints, x: f64) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    // 線形補間 (x1 == y1 && x2 == y2) の高速パス
    if cp.x1 == cp.y1 && cp.x2 == cp.y2 {
        return x as f32;
    }

    let x1 = f64::from(cp.x1) * INV_127;
    let y1 = f64::from(cp.y1) * INV_127;
    let x2 = f64::from(cp.x2) * INV_127;
    let y2 = f64::from(cp.y2) * INV_127;

    let t = solve_bezier_t(x, x1, x2);
    cubic_bezier(t, y1, y2) as f32
}

/// B_x(t) = target_x となる t ∈ [0, 1] を Newton-Raphson + 二分法フォールバックで求める。
fn solve_bezier_t(target_x: f64, x1: f64, x2: f64) -> f64 {
    let mut lo = 0.0_f64;
    let mut hi = 1.0_f64;
    let mut t = target_x;

    // まず Newton-Raphson で高速収束を試みる（区間 [lo, hi] を随時狭める）
    for _ in 0..MAX_NEWTON_ITERS {
        let bx = cubic_bezier(t, x1, x2);
        let err = bx - target_x;
        if err.abs() <= EPSILON {
            return t;
        }
        if err < 0.0 {
            lo = t;
        } else {
            hi = t;
        }
        let deriv = cubic_bezier_deriv(t, x1, x2);
        if deriv.abs() < 1e-6 {
            break;
        }
        let next = t - err / deriv;
        if next <= lo || next >= hi {
            t = 0.5 * (lo + hi);
        } else {
            t = next;
        }
    }

    // 残差が残る場合は確実な二分法で収束させる（0 <= x1, x2 <= 1 なので単調非減少）
    for _ in 0..MAX_BISECT_ITERS {
        t = 0.5 * (lo + hi);
        let bx = cubic_bezier(t, x1, x2);
        let err = bx - target_x;
        if err.abs() <= EPSILON || (hi - lo) <= EPSILON {
            break;
        }
        if err < 0.0 {
            lo = t;
        } else {
            hi = t;
        }
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_bezier_matches_identity() {
        for i in 0..=100 {
            let x = i as f64 / 100.0;
            let y = eval_mmd_bezier(BezierControlPoints::LINEAR, x);
            assert!((y - x as f32).abs() < 1e-5, "x={x}, y={y}");
        }
    }

    #[test]
    fn boundary_values_are_exact() {
        let ease_in_out = BezierControlPoints {
            x1: 64,
            y1: 0,
            x2: 64,
            y2: 127,
        };
        assert_eq!(eval_mmd_bezier(ease_in_out, 0.0), 0.0);
        assert_eq!(eval_mmd_bezier(ease_in_out, 1.0), 1.0);
        assert_eq!(eval_mmd_bezier(ease_in_out, -0.5), 0.0);
        assert_eq!(eval_mmd_bezier(ease_in_out, 1.5), 1.0);
    }

    #[test]
    fn ease_in_out_curve_shape_and_symmetry() {
        // 対称な S 字カーブ: (64, 0) - (63, 127)
        let s_curve = BezierControlPoints {
            x1: 64,
            y1: 0,
            x2: 63,
            y2: 127,
        };
        let y_quarter = eval_mmd_bezier(s_curve, 0.25);
        let y_mid = eval_mmd_bezier(s_curve, 0.5);
        let y_three_quarter = eval_mmd_bezier(s_curve, 0.75);

        assert!(y_quarter < 0.25, "ease-in should be below linear: {y_quarter}");
        assert!((y_mid - 0.5).abs() < 0.01, "midpoint should be ~0.5: {y_mid}");
        assert!(
            y_three_quarter > 0.75,
            "ease-out should be above linear: {y_three_quarter}"
        );
    }

    #[test]
    fn steep_step_like_bezier_converges_cleanly() {
        // 極端な制御点 (127, 0) - (0, 127) でも発散せず収束すること
        let extreme = BezierControlPoints {
            x1: 127,
            y1: 0,
            x2: 0,
            y2: 127,
        };
        for i in 0..=20 {
            let x = i as f64 / 20.0;
            let y = eval_mmd_bezier(extreme, x);
            assert!(y.is_finite() && (0.0..=1.0).contains(&y), "x={x}, y={y}");
        }
    }
}
