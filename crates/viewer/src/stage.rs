//! 1 本の映像の素材（モデル・モーション・カメラ・曲・台本・都市）をまとめ、時刻ごとの描画入力を作る。
//!
//! プレビューと MP4 書き出しで同じものを使う。時間軸は曲の秒で、VMD フレーム = (秒 - offset) × 30。

use std::path::{Path, PathBuf};

use camera_engine::{CameraEngine, EvaluatedCamera};
use glam::Vec3;
use model_engine::{
    Animator, PhysicsConfig, PmxModel, VmdMotion, parse_pmx_file, parse_vmd_motion_file,
};
use renderer::stage::{
    CityLayout, GlyphRaster, LyricPlacement, LyricQuad, ModelGpu, ModelPose, StageLook,
    StageRenderer, lyric_corners, model_screen_rect, place_lyric,
};
use stage_director::{AutoCamConfig, Project, Script, Theme, analyze_cached, generate_camera};
use tracing::{info, warn};
use vmd_core::{
    CameraKeyframe, ParseOptions, VmdCameraMotion, parse_vmd_camera_bytes, parse_vmd_camera_file,
};

pub struct StageSession {
    pub project: Project,
    pub model: Option<(PmxModel, PathBuf)>,
    animator: Option<Animator>,
    pub camera: VmdCameraMotion,
    pub script: Script,
    pub layout: CityLayout,
    pub audio: Option<lucid_core::decode::DecodedAudio>,
    pub audio_path: Option<PathBuf>,
    pub duration: f64,
    engine: CameraEngine,
    lyric_slot: Option<(u64, LyricPlacement)>,
    /// モデルを描くか（背景のみの書き出しでは false）
    pub show_model: bool,
}

/// 1 フレーム分の描画入力。
pub struct FrameData<'a> {
    pub camera: EvaluatedCamera,
    pub look: StageLook,
    pub safe_rect: [f32; 4],
    pub lyrics: Vec<LyricQuad>,
    pub pose: Option<ModelPose<'a>>,
}

fn empty_camera() -> VmdCameraMotion {
    let kf = CameraKeyframe {
        frame_number: 0,
        distance: -50.0,
        position: [0.0, 11.0, 0.0],
        rotation: [0.0; 3],
        interpolation: vmd_core::LINEAR_INTERPOLATION,
        view_angle: 30,
        perspective: 0,
    };
    parse_vmd_camera_bytes(
        &vmd_core::encode_vmd_camera_bytes(&[kf]),
        ParseOptions::default(),
    )
    .expect("default camera")
}

impl StageSession {
    pub fn load(project: Project) -> Result<Self, String> {
        let theme = Theme::named(&project.look.theme);
        // 曲と解析（キャッシュ）
        let audio_path = project
            .song
            .audio
            .as_ref()
            .map(|p| project.resolve(p))
            .filter(|p| p.exists());
        if project.song.audio.is_some() && audio_path.is_none() {
            warn!("曲ファイルが見つかりません。光と構造の演出なしで続けます");
        }
        let lrc = project
            .song
            .lrc
            .as_ref()
            .map(|p| project.resolve(p))
            .or_else(|| audio_path.as_ref().map(|a| a.with_extension("lrc")))
            .filter(|p| p.exists());
        let (audio, score) = match &audio_path {
            Some(a) => {
                let (au, sc) = analyze_cached(a, lrc.as_deref(), &project.cache_dir())
                    .map_err(|e| format!("曲を解析できません: {e:#}"))?;
                info!(
                    bpm = sc.music.bpm,
                    sections = sc.music.sections.len(),
                    lyrics = sc.lyrics.as_ref().map_or(0, |l| l.lines.len()),
                    "曲解析"
                );
                (Some(au), Some(sc))
            }
            None => (None, None),
        };

        // モーション
        let mut motion = VmdMotion::default();
        for p in &project.model.motion {
            let p = project.resolve(p);
            let m = parse_vmd_motion_file(&p)
                .map_err(|e| format!("モーションを読めません ({}): {e}", p.display()))?;
            info!(file = %p.display(), bones = m.bones.len(), morphs = m.morphs.len(), "モーション");
            motion.merge(m);
        }

        // モデル
        let model = match &project.model.pmx {
            Some(p) => {
                let p = project.resolve(p);
                let m = parse_pmx_file(&p)
                    .map_err(|e| format!("モデルを読めません ({}): {e}", p.display()))?;
                info!(name = %m.name, vertices = m.vertices.len(), bones = m.bones.len(), materials = m.materials.len(), "モデル");
                Some((m, p.parent().map(Path::to_path_buf).unwrap_or_default()))
            }
            None => None,
        };
        let animator = model.as_ref().map(|(m, _)| {
            let mut a = Animator::new(m, &motion);
            a.physics = PhysicsConfig {
                enabled: project.model.physics,
                ..Default::default()
            };
            if a.unmatched_tracks > 0 {
                info!(
                    count = a.unmatched_tracks,
                    "モデルに無いボーンのモーションは無視します"
                );
            }
            a
        });

        let motion_secs = motion.last_frame() as f64 / 30.0 + project.song.offset;
        let duration = audio
            .as_ref()
            .map(|a| a.duration())
            .unwrap_or(0.0)
            .max(if audio.is_none() { motion_secs } else { 0.0 });
        let script = match &score {
            Some(s) => Script::from_score(s, theme),
            None => Script::flat(duration.max(1.0), theme),
        };

        // カメラ: 自動生成 / VMD / 既定
        let camera = if let (false, Some(vmd)) = (project.camera.auto, project.camera.vmd.as_ref())
        {
            let p = project.resolve(vmd);
            let c = parse_vmd_camera_file(&p, ParseOptions::default())
                .map_err(|e| format!("カメラを読めません ({}): {e}", p.display()))?;
            if c.keyframes.is_empty() {
                empty_camera()
            } else {
                c
            }
        } else {
            match (&model, project.camera.auto || score.is_some()) {
                (Some((m, _)), true) => {
                    let mut probe = Animator::new(m, &motion);
                    probe.physics.enabled = false;
                    let center_bone = m
                        .bone_index("センター")
                        .or_else(|| m.bone_index("全ての親"))
                        .unwrap_or(0);
                    let (lo, hi) = m.bounds();
                    let cfg = AutoCamConfig {
                        model_height: (hi.y - lo.y).max(5.0),
                        offset: project.song.offset,
                        ..Default::default()
                    };
                    let probe = std::cell::RefCell::new(probe);
                    let center = |f: f64| {
                        let mut a = probe.borrow_mut();
                        a.evaluate(f.max(0.0));
                        a.bone_global(center_bone).w_axis.truncate()
                    };
                    let keys = generate_camera(&script, &cfg, &center);
                    info!(keys = keys.len(), "カメラを自動生成しました");
                    parse_vmd_camera_bytes(
                        &vmd_core::encode_vmd_camera_bytes(&keys),
                        ParseOptions::default(),
                    )
                    .map_err(|e| e.to_string())?
                }
                _ => empty_camera(),
            }
        };

        let layout = CityLayout::generate(project.look.city_seed, 260.0);
        Ok(Self {
            show_model: model.is_some(),
            model,
            animator,
            camera,
            script,
            layout,
            audio,
            audio_path,
            duration: duration.max(1.0),
            engine: CameraEngine::default(),
            lyric_slot: None,
            project,
        })
    }

    /// モデル・フォントを GPU に載せる。
    pub fn attach(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &mut StageRenderer,
    ) {
        let gpu = self
            .model
            .as_ref()
            .filter(|_| self.show_model)
            .map(|(m, dir)| {
                let g = ModelGpu::new(device, queue, renderer.globals_layout(), m, dir);
                if !g.missing_textures.is_empty() {
                    warn!(missing = ?g.missing_textures, "読めないテクスチャがあります");
                }
                g
            });
        renderer.set_model(device, queue, gpu);
        if let Some(a) = &mut self.animator {
            a.invalidate_positions();
        }
        let font = self
            .project
            .lyrics
            .font
            .as_ref()
            .and_then(|p| GlyphRaster::from_file(&self.project.resolve(p), 128.0))
            .or_else(|| GlyphRaster::system_default(128.0));
        if font.is_none() && !self.script.lyrics.is_empty() {
            warn!(
                "日本語フォントが見つからないため歌詞を表示できません（[lyrics] font で指定できます）"
            );
        }
        renderer.set_font(font);
    }

    pub fn look(&self, t: f64) -> StageLook {
        let l = &self.project.look;
        StageLook {
            base: self.script.theme.base,
            accent: self.script.theme.accent,
            power: self.script.power(t),
            beat: self.script.beat_pulse(t),
            background_max: l.background_max,
            model_brightness: l.model_brightness,
            bloom: l.bloom,
            reflection: l.reflection,
            shadow: l.shadow,
            scan: (t * 0.07).fract() as f32,
            ..Default::default()
        }
    }

    /// 時刻 t（曲の秒）の描画入力を作る。
    pub fn frame(
        &mut self,
        t: f64,
        lyrics_on: bool,
        renderer: &mut StageRenderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> FrameData<'_> {
        let (w, h) = renderer.size();
        let vmd_frame = ((t - self.project.song.offset) * 30.0).max(0.0);
        let camera = self
            .engine
            .evaluate_vmd_frame(&self.camera, vmd_frame, w, h)
            .expect("camera has at least one keyframe");

        // モデルの姿勢と画面上の範囲（中央セーフゾーン）
        let mut safe = None;
        if self.show_model
            && let Some(a) = &mut self.animator
        {
            a.evaluate(vmd_frame);
            let (lo, hi) = a.bone_positions().fold(
                (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
                |(l, h), p| (l.min(p), h.max(p)),
            );
            let m = Vec3::splat(2.0);
            let (lo, hi) = (
                Vec3::new(lo.x, lo.y.min(0.0), -hi.z) - m,
                Vec3::new(hi.x, hi.y, -lo.z) + m,
            );
            safe = model_screen_rect(camera.view_proj, lo, hi, w, h);
        }

        let lyrics = if lyrics_on {
            self.lyric_quads(t, &camera, safe, renderer, device, queue)
        } else {
            Vec::new()
        };
        let pose = if self.show_model {
            self.animator.as_ref().map(|a| {
                let o = a.output();
                ModelPose {
                    skin: o.skin,
                    positions: o.positions,
                    positions_changed: o.positions_changed,
                }
            })
        } else {
            None
        };
        FrameData {
            camera,
            look: self.look(t),
            safe_rect: safe.unwrap_or([0.0, 0.0, -1.0, -1.0]),
            lyrics,
            pose,
        }
    }

    fn lyric_quads(
        &mut self,
        t: f64,
        camera: &EvaluatedCamera,
        safe: Option<[f32; 4]>,
        renderer: &mut StageRenderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Vec<LyricQuad> {
        let Some((line, opacity)) = self.script.lyric_at(t) else {
            return Vec::new();
        };
        let (key, text, weak) = (line.key, renderer::stage::split_rows(&line.text), line.weak);
        let (w, h) = renderer.size();
        let eye = camera.state.camera_position;
        let fwd = camera.state.forward;
        let layout = &self.layout;
        let still_ok = |p: &LyricPlacement| {
            let (c, n, _, _) = layout.buildings[p.building].faces()[p.face];
            match renderer::stage::placement::face_probe(
                layout,
                camera.view_proj,
                p.building,
                p.face,
                p.offset,
                w,
                h,
            ) {
                Some((probe, _, sy))
                    if sy > 0.0
                        && sy < h as f32 * 0.9
                        && renderer::stage::placement::visible_from(
                            layout, eye, probe, p.building,
                        ) => {}
                _ => return false,
            }
            let v = camera.view_proj * glam::Vec4::from((c, 1.0));
            let ndc = v.truncate() / v.w.max(1e-3);
            v.w > 0.0
                && ndc.x.abs() < 0.95
                && ndc.y.abs() < 0.95
                && n.dot((eye - c).normalize_or_zero()) > 0.25
        };
        let slot = match self.lyric_slot {
            Some((k, p)) if k == key && still_ok(&p) => Some(p),
            _ => place_lyric(&self.layout, camera.view_proj, eye, fwd, w, h, safe, &text),
        };
        self.lyric_slot = slot.map(|p| (key, p));
        let Some(p) = slot else { return Vec::new() };
        let Some(aspect) = renderer.lyric_aspect(
            device,
            queue,
            key * 2 + p.vertical as u64,
            &text,
            p.vertical,
        ) else {
            return Vec::new();
        };
        // 画面の高さの 6.5%（弱い行は 4.5%）になる大きさ
        let (c, _, _, _) = self.layout.buildings[p.building].faces()[p.face];
        let dist = (c - eye).length();
        let frac = if weak { 0.045 } else { 0.065 };
        let screen_h = 2.0 * dist * (camera.state.fov_deg.to_radians() * 0.5).tan();
        let mut text_h = frac * screen_h;
        if p.vertical {
            // 縦書きは全体の長さを画面の 38% までに
            text_h = (text_h * 1.1).min(0.38 * screen_h * aspect);
        } else {
            text_h *= text.split('\n').count() as f32;
        }
        let corners = lyric_corners(&self.layout, p, aspect, text_h, camera.view_proj, w, h);
        vec![LyricQuad {
            key: key * 2 + p.vertical as u64,
            text,
            vertical: p.vertical,
            corners,
            opacity,
            glow: 0.4,
        }]
    }
}
