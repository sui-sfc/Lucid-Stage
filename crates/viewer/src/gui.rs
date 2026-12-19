//! Lucid Stage 3D プレビュービューワー（winit + wgpu）。
//!
//! オフライン PNG / MP4 レンダラーと同一の `CameraEngine`・`StageScore`・`StageRenderer` を使用する。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use camera_engine::{AutoCameraConfig, CameraEngine, TimelinePosition, generate_auto_camera};
use renderer::{
    OffscreenPngRenderer, SceneMode, StageRenderOptions, StageRenderer, frame_png_path,
};
use stage_score::{StageScore, decode_audio_file, load_lrc_file, load_or_analyze_score};
use tracing::{error, info};
use vmd_core::{
    ParseOptions, VmdCameraMotion, encode_vmd_camera_bytes, parse_vmd_camera_bytes,
    parse_vmd_camera_file,
};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use winit::window::{Window, WindowId};

use crate::audio::AudioOut;
use crate::diagnostics::{format_camera_report, log_vmd_summary};
use crate::fixtures::test_a_fixed;
use crate::model_track::{ModelArgs, ModelTrack};

/// ビューワー起動時の初期設定。
#[derive(Debug, Clone)]
pub struct ViewerLaunchConfig {
    pub vmd: Option<PathBuf>,
    pub audio: Option<PathBuf>,
    pub lrc: Option<PathBuf>,
    pub auto_camera: bool,
    pub initial_frame: u32,
    pub cache_dir: PathBuf,
    pub render_options: StageRenderOptions,
    /// PMX モデル + ダンスモーション（任意）
    pub model: ModelArgs,
}

impl Default for ViewerLaunchConfig {
    fn default() -> Self {
        Self {
            vmd: None,
            audio: None,
            lrc: None,
            auto_camera: false,
            initial_frame: 0,
            cache_dir: PathBuf::from(".lucid-stage-cache"),
            render_options: StageRenderOptions::default(),
            model: ModelArgs::default(),
        }
    }
}

pub fn run_viewer(cfg: ViewerLaunchConfig) -> Result<(), String> {
    let engine = CameraEngine::default();

    let score = if let Some(audio_path) = &cfg.audio {
        let (sc, hit) = load_or_analyze_score(audio_path, cfg.lrc.as_deref(), &cfg.cache_dir)
            .map_err(|e| e.to_string())?;
        info!(
            cache_hit = hit,
            bpm = sc.bpm,
            sections = sc.sections.len(),
            lyrics = sc.lyrics.len(),
            "Loaded stage score for viewer"
        );
        sc
    } else {
        let mut sc = StageScore::default_ambient(60.0);
        if let Some(lrc_path) = &cfg.lrc {
            sc.lyrics = load_lrc_file(lrc_path, sc.duration).map_err(|e| e.to_string())?;
        }
        sc
    };

    let motion = if let Some(path) = &cfg.vmd {
        let m = parse_vmd_camera_file(path, ParseOptions::default()).map_err(|e| e.to_string())?;
        log_vmd_summary(&m);
        m
    } else if cfg.auto_camera {
        let kfs = generate_auto_camera(&score, AutoCameraConfig::default(), &engine);
        let bytes = encode_vmd_camera_bytes(&kfs);
        let mut m =
            parse_vmd_camera_bytes(&bytes, ParseOptions::default()).map_err(|e| e.to_string())?;
        m.source_name = Some(format!("auto-camera ({})", score.title));
        log_vmd_summary(&m);
        m
    } else {
        info!("No VMD specified; loading built-in Test A (fixed camera) fixture");
        let bytes = encode_vmd_camera_bytes(&test_a_fixed());
        let mut m =
            parse_vmd_camera_bytes(&bytes, ParseOptions::default()).map_err(|e| e.to_string())?;
        m.source_name = Some("built-in: Test A (fixed)".to_string());
        log_vmd_summary(&m);
        m
    };

    let model = ModelTrack::load(&cfg.model)?;

    let event_loop = EventLoop::new().map_err(|e| format!("failed to create event loop: {e}"))?;
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = ViewerApp::new(
        motion,
        score,
        cfg.initial_frame,
        cfg.render_options,
        cfg.cache_dir,
        cfg.audio,
        cfg.lrc,
    );
    app.model = model;
    if let Some(p) = &app.audio_path.clone() {
        app.load_audio(p);
    }
    event_loop
        .run_app(&mut app)
        .map_err(|e| format!("event loop error: {e}"))
}

struct GpuState {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    adapter_info: wgpu::AdapterInfo,
    config: wgpu::SurfaceConfiguration,
    stage: StageRenderer,
    // Surface より後に破棄されるようウィンドウは最後に配置する
    window: Arc<Window>,
}

struct ViewerApp {
    gpu: Option<GpuState>,
    engine: CameraEngine,
    motion: VmdCameraMotion,
    score: StageScore,
    render_options: StageRenderOptions,
    cache_dir: PathBuf,
    audio_path: Option<PathBuf>,
    lrc_path: Option<PathBuf>,
    current_frame: u32,
    playing: bool,
    play_anchor_time: Instant,
    play_anchor_frame: u32,
    modifiers: ModifiersState,
    last_error: Option<String>,
    model: Option<ModelTrack>,
    /// 曲の再生（あれば映像の時計として使う）
    audio: Option<AudioOut>,
}

impl ViewerApp {
    fn new(
        motion: VmdCameraMotion,
        score: StageScore,
        initial_frame: u32,
        render_options: StageRenderOptions,
        cache_dir: PathBuf,
        audio_path: Option<PathBuf>,
        lrc_path: Option<PathBuf>,
    ) -> Self {
        Self {
            gpu: None,
            engine: CameraEngine::default(),
            motion,
            score,
            render_options,
            cache_dir,
            audio_path,
            lrc_path,
            current_frame: initial_frame,
            playing: false,
            play_anchor_time: Instant::now(),
            play_anchor_frame: initial_frame,
            modifiers: ModifiersState::empty(),
            last_error: None,
            model: None,
            audio: None,
        }
    }

    /// 曲を読み込んで再生できるようにする（失敗しても映像だけで続ける）。
    fn load_audio(&mut self, path: &Path) {
        self.audio = None;
        let out = decode_audio_file(path)
            .map_err(|e| e.to_string())
            .and_then(|d| AudioOut::new(d.samples, usize::from(d.channels), d.sample_rate));
        match out {
            Ok(a) => {
                info!("Audio playback ready: {}", path.display());
                self.audio = Some(a);
                self.sync_audio();
            }
            Err(e) => error!("Audio playback unavailable ({}): {e}", path.display()),
        }
    }

    /// 再生／停止・シークを音声に反映する。
    fn sync_audio(&self) {
        if let Some(a) = &self.audio {
            a.set_playing(false);
            a.seek(f64::from(self.current_frame) / 30.0);
            a.set_playing(self.playing);
        }
    }

    fn handle_dropped_file(&mut self, path: &Path) {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        match ext.as_str() {
            "vmd" => match parse_vmd_camera_file(path, ParseOptions::default()) {
                Ok(m) => {
                    log_vmd_summary(&m);
                    self.current_frame = m.first_frame().unwrap_or(0);
                    self.playing = false;
                    self.motion = m;
                    self.last_error = None;
                }
                Err(e) => {
                    error!("VMD load error (viewer stays alive): {e}");
                    self.last_error = Some(e.to_string());
                }
            },
            "lrc" => {
                self.lrc_path = Some(path.to_path_buf());
                match load_lrc_file(path, self.score.duration) {
                    Ok(lines) => {
                        info!("Loaded {} LRC lines from {}", lines.len(), path.display());
                        self.score.lyrics = lines;
                        self.last_error = None;
                    }
                    Err(e) => {
                        error!("LRC load error: {e}");
                        self.last_error = Some(e.to_string());
                    }
                }
            }
            "mp3" | "flac" | "wav" | "ogg" | "m4a" => {
                self.audio_path = Some(path.to_path_buf());
                self.load_audio(path);
                match load_or_analyze_score(path, self.lrc_path.as_deref(), &self.cache_dir) {
                    Ok((sc, hit)) => {
                        info!(
                            cache_hit = hit,
                            "Loaded audio score from {}",
                            path.display()
                        );
                        self.score = sc;
                        self.last_error = None;
                    }
                    Err(e) => {
                        error!("Audio analysis error: {e}");
                        self.last_error = Some(e.to_string());
                    }
                }
            }
            _ => {
                self.last_error = Some(format!("unsupported file extension: .{ext}"));
            }
        }
        self.update_window_title();
    }

    fn max_timeline_frame(&self) -> u32 {
        let vmd_last = self.motion.last_frame().unwrap_or(0);
        let score_last = (self.score.duration * 30.0).round() as u32;
        let model_last = self.model.as_ref().map_or(0, ModelTrack::last_frame);
        vmd_last.max(score_last).max(model_last)
    }

    fn update_window_title(&self) {
        let Some(gpu) = &self.gpu else { return };
        let name = self.motion.source_name.as_deref().unwrap_or("Camera");
        let last = self.max_timeline_frame();
        let state_str = if self.playing { "PLAY" } else { "PAUSE" };
        let scene_str = match self.render_options.scene_mode {
            SceneMode::ScanCity => self.render_options.theme.label(),
            SceneMode::DebugVerification => "DebugP0",
        };
        let lyr_str = if self.render_options.lyrics_enabled {
            "ON"
        } else {
            "OFF"
        };
        let sil_str = if self.render_options.silhouette_enabled {
            "ON"
        } else {
            "OFF"
        };

        let title = if let Some(err) = &self.last_error {
            format!("Lucid Stage | ERROR: {err}")
        } else {
            format!(
                "Lucid Stage | {name} | F:{}/{last} [{state_str}] | {scene_str} | Luma:{:.2} | Lyr:{lyr_str} Sil:{sil_str} | [Space ←/→ Tab S:Sil T:Lyr C:Theme [/]:Luma P:PNG L:Log]",
                self.current_frame, self.render_options.max_luma,
            )
        };
        gpu.window.set_title(&title);
    }

    fn capture_current_frame_png(&mut self) {
        let Some(gpu) = &self.gpu else { return };
        let width = 1920;
        let height = 1080;
        let Some(cam) = self
            .engine
            .evaluate_frame(&self.motion, self.current_frame, width, height)
        else {
            return;
        };
        let t = f64::from(self.current_frame) / 30.0;
        let cue = self.score.evaluate_cue(t);
        let out_path = frame_png_path(Path::new("output"), u64::from(self.current_frame));
        let mut offscreen = OffscreenPngRenderer::from_device(
            gpu.device.clone(),
            gpu.queue.clone(),
            gpu.adapter_info.clone(),
            width,
            height,
        );
        if let Some(m) = &mut self.model {
            m.attach(
                &gpu.device,
                &gpu.queue,
                renderer::OFFSCREEN_COLOR_FORMAT,
                offscreen.stage_mut(),
            );
            m.update(
                &gpu.queue,
                offscreen.stage_mut(),
                f64::from(self.current_frame),
            );
        }
        match offscreen.render_stage_to_png(&cam, &cue, self.render_options, &out_path) {
            Ok(()) => info!("Saved PNG: {}", out_path.display()),
            Err(e) => error!("PNG save failed: {e}"),
        }
    }

    fn dump_current_camera(&self) {
        let (w, h) = self
            .gpu
            .as_ref()
            .map(|g| (g.config.width, g.config.height))
            .unwrap_or((1920, 1080));
        if let Some(cam) = self
            .engine
            .evaluate_frame(&self.motion, self.current_frame, w, h)
        {
            let t = f64::from(self.current_frame) / 30.0;
            let cue = self.score.evaluate_cue(t);
            println!("{}", format_camera_report(&cam, w, h));
            println!(
                "[StageCue] t={:.3}s section={} final_chorus={} intensity={:.3} beat={:.3} win={:.3} lyric={:?}",
                cue.time,
                cue.section_kind.label_str(),
                cue.is_final_chorus,
                cue.intensity,
                cue.beat_pulse,
                cue.window_density,
                cue.active_lyric.as_ref().map(|l| (&l.text, l.confidence)),
            );
        }
    }

    fn render_frame(&mut self) {
        if self.playing {
            let elapsed = self.play_anchor_time.elapsed().as_secs_f64();
            let pos = TimelinePosition::from_seconds(elapsed, 30, 1);
            let max_frame = self.max_timeline_frame();
            // 曲があれば再生位置そのものを時計にする（映像と音がずれない）
            let next = match &self.audio {
                Some(a) => (a.seconds() * 30.0) as u32,
                None => self.play_anchor_frame.saturating_add(pos.frame as u32),
            };
            if next > max_frame && max_frame > 0 {
                self.current_frame = max_frame;
                self.playing = false;
                self.sync_audio();
            } else {
                self.current_frame = next;
            }
            self.update_window_title();
        }

        let Some(gpu) = &mut self.gpu else { return };
        let Some(cam) = self.engine.evaluate_frame(
            &self.motion,
            self.current_frame,
            gpu.config.width,
            gpu.config.height,
        ) else {
            return;
        };

        let frame = match gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(tex)
            | wgpu::CurrentSurfaceTexture::Suboptimal(tex) => tex,
            wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Outdated => {
                gpu.surface.configure(&gpu.device, &gpu.config);
                return;
            }
            wgpu::CurrentSurfaceTexture::Timeout
            | wgpu::CurrentSurfaceTexture::Occluded
            | wgpu::CurrentSurfaceTexture::Validation => return,
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let t = f64::from(self.current_frame) / 30.0;
        let cue = self.score.evaluate_cue(t);
        if let Some(m) = &mut self.model {
            m.update(&gpu.queue, &mut gpu.stage, f64::from(self.current_frame));
        }

        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("viewer_stage_encoder"),
            });
        gpu.stage.render_frame(
            &gpu.queue,
            &mut encoder,
            &view,
            &cam,
            &cue,
            self.render_options,
        );
        gpu.queue.submit(Some(encoder.finish()));
        gpu.window.pre_present_notify();
        gpu.queue.present(frame);
    }
}

impl ApplicationHandler for ViewerApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("Lucid Stage | Stage Background Viewer")
            .with_inner_size(LogicalSize::new(1280.0, 720.0));
        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .expect("failed to create viewer window"),
        );

        let instance = wgpu::Instance::default();
        let surface = instance
            .create_surface(window.clone())
            .expect("failed to create wgpu surface");
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            ..Default::default()
        }))
        .expect("no compatible GPU adapter found for viewer");

        let adapter_info = adapter.get_info();
        info!(
            adapter = %adapter_info.name,
            backend = ?adapter_info.backend,
            "Initialized viewer GPU"
        );

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("lucid_stage_viewer_device"),
            ..Default::default()
        }))
        .expect("failed to request wgpu device");

        let size = window.inner_size();
        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb())
            .unwrap_or(caps.formats[0]);

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
            color_space: wgpu::SurfaceColorSpace::default(),
        };
        surface.configure(&device, &config);

        let mut stage = StageRenderer::new(&device, format, config.width, config.height);
        if let Some(m) = &self.model {
            m.attach(&device, &queue, format, &mut stage);
        }

        self.gpu = Some(GpuState {
            surface,
            device,
            queue,
            adapter_info,
            config,
            stage,
            window,
        });
        self.update_window_title();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::ModifiersChanged(m) => {
                self.modifiers = m.state();
            }
            WindowEvent::Resized(new_size) => {
                if let Some(gpu) = &mut self.gpu
                    && new_size.width > 0
                    && new_size.height > 0
                {
                    gpu.config.width = new_size.width;
                    gpu.config.height = new_size.height;
                    gpu.surface.configure(&gpu.device, &gpu.config);
                    gpu.stage
                        .resize(&gpu.device, new_size.width, new_size.height);
                }
            }
            WindowEvent::DroppedFile(path) => {
                self.handle_dropped_file(&path);
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let step = if self.modifiers.shift_key() { 10 } else { 1 };
                let before = (self.playing, self.current_frame);
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::Space) => {
                        self.playing = !self.playing;
                        if self.playing {
                            self.play_anchor_time = Instant::now();
                            self.play_anchor_frame = self.current_frame;
                        }
                        self.update_window_title();
                    }
                    PhysicalKey::Code(KeyCode::ArrowRight) => {
                        self.playing = false;
                        self.current_frame = self.current_frame.saturating_add(step);
                        self.update_window_title();
                    }
                    PhysicalKey::Code(KeyCode::ArrowLeft) => {
                        self.playing = false;
                        self.current_frame = self.current_frame.saturating_sub(step);
                        self.update_window_title();
                    }
                    PhysicalKey::Code(KeyCode::Home) => {
                        self.playing = false;
                        self.current_frame = self.motion.first_frame().unwrap_or(0);
                        self.update_window_title();
                    }
                    PhysicalKey::Code(KeyCode::End) => {
                        self.playing = false;
                        self.current_frame = self.max_timeline_frame();
                        self.update_window_title();
                    }
                    PhysicalKey::Code(KeyCode::Tab) => {
                        self.render_options.scene_mode = self.render_options.scene_mode.toggle();
                        self.update_window_title();
                    }
                    PhysicalKey::Code(KeyCode::KeyS) => {
                        self.render_options.silhouette_enabled =
                            !self.render_options.silhouette_enabled;
                        self.update_window_title();
                    }
                    PhysicalKey::Code(KeyCode::KeyT) => {
                        self.render_options.lyrics_enabled = !self.render_options.lyrics_enabled;
                        self.update_window_title();
                    }
                    PhysicalKey::Code(KeyCode::KeyC) => {
                        self.render_options.theme = self.render_options.theme.next();
                        self.update_window_title();
                    }
                    PhysicalKey::Code(KeyCode::BracketLeft) => {
                        self.render_options.max_luma =
                            (self.render_options.max_luma - 0.05).clamp(0.20, 1.0);
                        self.update_window_title();
                    }
                    PhysicalKey::Code(KeyCode::BracketRight) => {
                        self.render_options.max_luma =
                            (self.render_options.max_luma + 0.05).clamp(0.20, 1.0);
                        self.update_window_title();
                    }
                    PhysicalKey::Code(KeyCode::KeyP) => {
                        self.capture_current_frame_png();
                    }
                    PhysicalKey::Code(KeyCode::KeyL) => {
                        self.dump_current_camera();
                    }
                    PhysicalKey::Code(KeyCode::Escape) => event_loop.exit(),
                    _ => {}
                }
                if before != (self.playing, self.current_frame) {
                    self.sync_audio();
                }
            }
            WindowEvent::RedrawRequested => {
                self.render_frame();
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(gpu) = &self.gpu {
            gpu.window.request_redraw();
        }
    }
}
