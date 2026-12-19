//! 描画設定。街の配色は Lucid と同じくセクションごとに曲の解析から決まる。
//! 背景の明度上限を設け、前景モデルが埋もれないようにする。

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

/// ステージ描画のカスタマイズ設定（プレビュー・PNG・MP4 共通）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StageRenderOptions {
    pub scene_mode: SceneMode,
    /// 背景の最大輝度上限 (`0.20..=1.00`, 既定 `0.65`)。前景モデルが埋もれないように制限する。
    pub max_luma: f32,
    /// 歌詞の字幕のオン／オフ。
    pub lyrics_enabled: bool,
    /// 中央の人型シルエットプレビューオン／オフ。
    pub silhouette_enabled: bool,
}

impl Default for StageRenderOptions {
    fn default() -> Self {
        Self {
            scene_mode: SceneMode::ScanCity,
            max_luma: 0.85,
            lyrics_enabled: true,
            silhouette_enabled: false,
        }
    }
}
