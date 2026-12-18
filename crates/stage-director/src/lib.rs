//! Stage Director: 曲解析（Lucid の Visual Score）を演出台本にし、カメラを自動生成する。
//!
//! GPU に依存しない。描画は `renderer`、書き出し・GUI は `lucid-stage` が受け持つ。

pub mod analysis;
pub mod autocam;
pub mod project;
pub mod script;

pub use analysis::{analyze_cached, load_lrc};
pub use autocam::{AutoCamConfig, generate_camera};
pub use project::{LyricsMode, Project};
pub use script::{LyricLineCue, Script, Theme};
