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
    /// Hand in Hand / ライブステージ向けのシアンティール線画＋ビビッドマゼンタ走査光。
    #[default]
    MiraiTeal,
    /// Lucid 標準継承の青白ワイヤーフレーム＋電撃オレンジ走査光。
    ScanCyan,
    /// 夜の都市向けエレクトリックバイオレット線画＋ネオンピンク走査光。
    VioletPulse,
    /// アンバーゴールド線画＋アイスシアン走査光。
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

    /// `(base_line_rgb, accent_scan_rgb, sky_low_rgb, sky_high_rgb)` を線形 RGB で返す。
    pub fn palette(self) -> ([f32; 3], [f32; 3], [f32; 3], [f32; 3]) {
        match self {
            Self::MiraiTeal => (
                [0.22, 0.86, 0.90],
                [1.00, 0.28, 0.62],
                [0.008, 0.014, 0.024],
                [0.003, 0.006, 0.012],
            ),
            Self::ScanCyan => (
                [0.55, 0.72, 0.94],
                [1.00, 0.44, 0.12],
                [0.006, 0.010, 0.020],
                [0.002, 0.004, 0.010],
            ),
            Self::VioletPulse => (
                [0.52, 0.44, 1.00],
                [1.00, 0.30, 0.68],
                [0.010, 0.006, 0.022],
                [0.004, 0.002, 0.010],
            ),
            Self::AmberNoir => (
                [0.95, 0.68, 0.24],
                [0.22, 0.86, 1.00],
                [0.012, 0.008, 0.006],
                [0.004, 0.003, 0.005],
            ),
        }
    }
}

/// ステージ描画のカスタマイズ設定（プレビュー・PNG・MP4 共通）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StageRenderOptions {
    pub scene_mode: SceneMode,
    pub theme: StageTheme,
    /// 背景の最大輝度上限 (`0.20..=1.00`, 既定 `0.65`)。前景モデルが埋もれないように制限する。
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
            max_luma: 0.65,
            lyrics_enabled: true,
            silhouette_enabled: false,
        }
    }
}
