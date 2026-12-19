//! Model Engine: PMX モデル・モーション VMD の読み込みと、ボーン変形・モーフ・簡易物理の評価。
//!
//! GPU に依存しない。描画側は [`pose::Animator::evaluate`] のスキニング行列と頂点位置だけを使う。

mod collision;
pub mod motion;
pub mod pmx;
pub mod pose;
mod reader;
pub mod writer;

pub use motion::{VmdMotion, parse_vmd_motion, parse_vmd_motion_file};
pub use pmx::{PmxModel, parse_pmx, parse_pmx_file};
pub use pose::{Animator, PhysicsConfig, PoseOutput};

#[derive(Debug, thiserror::Error)]
pub enum ModelError {
    #[error("ファイルを読めません: {0}: {1}")]
    Io(String, #[source] std::io::Error),
    #[error("データが途中で終わっています ({what}, offset {offset})")]
    Eof { what: &'static str, offset: usize },
    #[error("件数が不正です ({what} = {count}, offset {offset})")]
    BadCount {
        what: &'static str,
        count: i64,
        offset: usize,
    },
    #[error("{0}")]
    Format(String),
}

#[cfg(test)]
mod tests;
