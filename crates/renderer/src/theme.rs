//! テーマカラーパレット（基調＋アクセント＋白）と描画設定。
//!
//! 仕様書 2 節:
//! - 色はテーマごとに「基調＋アクセント＋白」まで。歌詞は白で固定。
//! - 背景の明度上限を設け、前景モデルが埋もれないようにする。

/// 表示シーン種別（P1 都市背景 / P0 座標検証シーン）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SceneMode {
    #[default]
    ScanCity,
    DebugVerification,
}

impl SceneMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "city" | "scancity" | "scan_city" | "stage" => Some(Self::ScanCity),
            "debug" | "verify" | "p0" => Some(Self::DebugVerification),
            _ => None,
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::ScanCity => Self::DebugVerification,
            Self::DebugVerification => Self::ScanCity,
        }
    }
}

/// テーマプリセット（各テーマは基調色＋アクセント色＋白で構成）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StageTheme {
    /// Hand in Hand / ライブステージ向けのティールシアン基調＋マゼンタアクセント。
    #[default]
    MiraiTeal,
    /// Lucid 継承のクラシック SCAN CITY シアン＋ミントアクセント。
    ScanCyan,
    /// 夜の都市向けバイオレット基調＋ネオンピンクアクセント。
    VioletPulse,
    /// 暖色ネオン基調＋クールシアンアクセント。
    AmberNoir,
}

impl StageTheme {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "mirai" | "mirai-teal" | "mirai_teal" | "teal" => Some(Self::MiraiTeal),
            "cyan" | "scan" | "scan-cyan" | "scan_cyan" => Some(Self::ScanCyan),
            "violet" | "violet-pulse" | "violet_pulse" | "purple" => Some(Self::VioletPulse),
            "amber" | "amber-noir" | "amber_noir" | "gold" => Some(Self::AmberNoir),
            _ => None,
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::MiraiTeal => Self::ScanCyan,
            Self::ScanCyan => Self::VioletPulse,
            Self::VioletPulse => Self::AmberNoir,
            Self::AmberNoir => Self::MiraiTeal,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::MiraiTeal => "MiraiTeal",
            Self::ScanCyan => "ScanCyan",
            Self::VioletPulse => "VioletPulse",
            Self::AmberNoir => "AmberNoir",
        }
    }

    /// `(base_rgb, accent_rgb, sky_bottom_rgb, sky_top_rgb)` を線形 RGB で返す。
    pub fn palette(self) -> ([f32; 3], [f32; 3], [f32; 3], [f32; 3]) {
        match self {
            Self::MiraiTeal => (
                [0.10, 0.85, 0.82],
                [0.98, 0.28, 0.64],
                [0.015, 0.038, 0.055],
                [0.004, 0.008, 0.018],
            ),
            Self::ScanCyan => (
                [0.14, 0.76, 1.00],
                [0.32, 0.96, 0.72],
                [0.012, 0.032, 0.060],
                [0.003, 0.007, 0.016],
            ),
            Self::VioletPulse => (
                [0.52, 0.36, 1.00],
                [1.00, 0.34, 0.68],
                [0.025, 0.015, 0.055],
                [0.006, 0.004, 0.016],
            ),
            Self::AmberNoir => (
                [1.00, 0.64, 0.18],
                [0.20, 0.84, 1.00],
                [0.038, 0.022, 0.012],
                [0.008, 0.006, 0.008],
            ),
        }
    }
}

/// ステージ描画のカスタマイズ設定（プレビュー・PNG・MP4 共通）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StageRenderOptions {
    pub scene_mode: SceneMode,
    pub theme: StageTheme,
    /// 背景の最大輝度上限 (`0.20..=1.00`, 既定 `0.58`)。前景モデルが埋もれないように制限する。
    pub max_luma: f32,
    /// ビル側面への歌詞表示オン／オフ。
    pub lyrics_enabled: bool,
    /// 中央の人型シルエットプレビューオン／オフ。
    pub silhouette_enabled: bool,
}

impl Default for StageRenderOptions {
    fn default() -> Self {
        Self {
            scene_mode: SceneMode::ScanCity,
            theme: StageTheme::MiraiTeal,
            max_luma: 0.58,
            lyrics_enabled: true,
            silhouette_enabled: false,
        }
    }
}
