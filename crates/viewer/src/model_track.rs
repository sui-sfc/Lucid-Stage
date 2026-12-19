//! PMX モデル + ダンスモーション（VMD）の読み込みと、フレームごとの姿勢計算。
//!
//! `view` / `render` / `export-mp4` 共通。`--pmx <model.pmx> --motion <dance.vmd>` で指定し、
//! モデルは SCAN CITY のシルエットの位置にそのまま立つ。

use std::path::{Path, PathBuf};

use model_engine::{
    Animator, PhysicsConfig, PmxModel, VmdMotion, parse_pmx_file, parse_vmd_motion_file,
};
use renderer::{ModelGpu, ModelPose, StageRenderer};
use tracing::{info, warn};

/// コマンドライン引数で受け取るモデル指定。
#[derive(Debug, Clone, Default)]
pub struct ModelArgs {
    pub pmx: Option<PathBuf>,
    /// 複数指定すると 1 本に合成する（体・表情・リップを別ファイルで持つ場合など）
    pub motions: Vec<PathBuf>,
    pub no_physics: bool,
}

impl ModelArgs {
    /// `--pmx` / `--motion` / `--no-physics` なら読み取って `true` を返す。
    pub fn parse_flag(&mut self, args: &[String], i: &mut usize) -> Result<bool, String> {
        let value = |i: &mut usize, flag: &str| -> Result<PathBuf, String> {
            *i += 1;
            args.get(*i)
                .map(PathBuf::from)
                .ok_or_else(|| format!("missing value for {flag}"))
        };
        match args[*i].as_str() {
            "--pmx" => self.pmx = Some(value(i, "--pmx")?),
            "--motion" => self.motions.push(value(i, "--motion")?),
            "--no-physics" => self.no_physics = true,
            _ => return Ok(false),
        }
        Ok(true)
    }
}

pub struct ModelTrack {
    model: PmxModel,
    dir: PathBuf,
    animator: Animator,
    last_frame: u32,
}

impl ModelTrack {
    /// `--pmx` が無ければ `None`（従来どおりシルエット or 背景のみ）。
    pub fn load(args: &ModelArgs) -> Result<Option<Self>, String> {
        let Some(pmx) = &args.pmx else {
            if !args.motions.is_empty() {
                warn!("--motion は --pmx と一緒に指定してください（無視します）");
            }
            return Ok(None);
        };
        let model = parse_pmx_file(pmx)
            .map_err(|e| format!("モデルを読めません ({}): {e}", pmx.display()))?;
        info!(
            name = %model.name,
            vertices = model.vertices.len(),
            bones = model.bones.len(),
            materials = model.materials.len(),
            "PMX モデル"
        );
        let mut motion = VmdMotion::default();
        for p in &args.motions {
            let m = parse_vmd_motion_file(p)
                .map_err(|e| format!("モーションを読めません ({}): {e}", p.display()))?;
            info!(file = %p.display(), bones = m.bones.len(), morphs = m.morphs.len(), "モーション");
            motion.merge(m);
        }
        let mut animator = Animator::new(&model, &motion);
        animator.physics = PhysicsConfig {
            enabled: !args.no_physics,
            ..Default::default()
        };
        if animator.unmatched_tracks > 0 {
            info!(
                count = animator.unmatched_tracks,
                "モデルに無いボーンのモーションは無視します"
            );
        }
        Ok(Some(Self {
            dir: pmx.parent().map(Path::to_path_buf).unwrap_or_default(),
            last_frame: motion.last_frame(),
            model,
            animator,
        }))
    }

    /// モーションの最終フレーム（30fps）。
    pub fn last_frame(&self) -> u32 {
        self.last_frame
    }

    /// GPU 資源を作ってステージに載せる。
    pub fn attach(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        color_format: wgpu::TextureFormat,
        stage: &mut StageRenderer,
    ) {
        let gpu = ModelGpu::new(device, queue, color_format, &self.model, &self.dir);
        if !gpu.missing_textures.is_empty() {
            warn!(missing = ?gpu.missing_textures, "読めなかったテクスチャがあります");
        }
        stage.set_model(Some(gpu));
    }

    /// `frame`（30fps、小数可）の姿勢を計算してステージへ送る。
    pub fn update(&mut self, queue: &wgpu::Queue, stage: &mut StageRenderer, frame: f64) {
        let o = self.animator.evaluate(frame.max(0.0));
        stage.set_model_pose(
            queue,
            &ModelPose {
                skin: o.skin,
                positions: o.positions,
                positions_changed: o.positions_changed,
            },
        );
    }
}
