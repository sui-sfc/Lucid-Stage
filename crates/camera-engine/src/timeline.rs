//! 時間軸・フレーム管理（有理数 FPS 対応）。
//!
//! VMD カメラの基準フレームレートは 30fps としつつ、将来的な 60fps や 29.97fps 等への拡張を妨げない。

/// MMD VMD の基準フレームレート (30 fps)。
pub const VMD_BASE_FPS: f64 = 30.0;

/// タイムライン上の現在位置（有理数 FPS ベース）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimelinePosition {
    pub frame: u64,
    pub fps_num: u32,
    pub fps_den: u32,
}

impl TimelinePosition {
    /// P0 標準の 30fps でタイムライン位置を生成する。
    pub const fn new_30fps(frame: u64) -> Self {
        Self {
            frame,
            fps_num: 30,
            fps_den: 1,
        }
    }

    /// 任意の有理数 FPS でタイムライン位置を生成する。
    ///
    /// # Panics
    /// `fps_num == 0` または `fps_den == 0` の場合。
    pub const fn new(frame: u64, fps_num: u32, fps_den: u32) -> Self {
        assert!(fps_num > 0 && fps_den > 0, "FPS numerator and denominator must be > 0");
        Self {
            frame,
            fps_num,
            fps_den,
        }
    }

    /// FPS を浮動小数点数として取得する。
    pub fn fps_f64(&self) -> f64 {
        f64::from(self.fps_num) / f64::from(self.fps_den)
    }

    /// 現在のタイムライン位置を秒数に変換する。
    pub fn to_seconds(&self) -> f64 {
        (self.frame as f64) * f64::from(self.fps_den) / f64::from(self.fps_num)
    }

    /// VMD 基準（30fps）でのフレーム番号（サブフレーム含む `f64`）に変換する。
    ///
    /// 30/1 fps の場合は丸め誤差ゼロで `self.frame as f64` を返す。
    pub fn to_vmd_frame(&self) -> f64 {
        if self.fps_num == 30 && self.fps_den == 1 {
            self.frame as f64
        } else {
            self.to_seconds() * VMD_BASE_FPS
        }
    }

    /// 秒数から最も近いフレーム位置を生成する。
    pub fn from_seconds(seconds: f64, fps_num: u32, fps_den: u32) -> Self {
        assert!(fps_num > 0 && fps_den > 0, "FPS numerator and denominator must be > 0");
        let clamped = seconds.max(0.0);
        let frame = (clamped * f64::from(fps_num) / f64::from(fps_den)).round() as u64;
        Self {
            frame,
            fps_num,
            fps_den,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tc010_timeline_30fps_exact_conversion() {
        let pos = TimelinePosition::new_30fps(90);
        assert!((pos.to_seconds() - 3.0).abs() < 1e-12);
        assert_eq!(pos.to_vmd_frame(), 90.0);
    }

    #[test]
    fn timeline_60fps_maps_to_vmd_subframes() {
        let pos = TimelinePosition::new(1, 60, 1);
        assert!((pos.to_vmd_frame() - 0.5).abs() < 1e-12);

        let pos2 = TimelinePosition::new(60, 60, 1);
        assert!((pos2.to_vmd_frame() - 30.0).abs() < 1e-12);
    }

    #[test]
    fn timeline_from_seconds_roundtrip() {
        let pos = TimelinePosition::from_seconds(2.5, 30, 1);
        assert_eq!(pos.frame, 75);
    }
}
