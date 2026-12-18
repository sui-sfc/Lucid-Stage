//! 検証用 3D ビューワー（winit + wgpu）。
//!
//! オフライン PNG レンダラーと同一の `CameraEngine` および `SceneRenderer` を使用する。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use camera_engine::{CameraEngine, TimelinePosition};
use renderer::{OffscreenPngRenderer, SceneRenderer, frame_png_path};
use tracing::{error, info};
use vmd_core::{ParseOptions, VmdCameraMotion, encode_vmd_camera_bytes, parse_vmd_camera_bytes, parse_vmd_camera_file};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use winit::window::{Window, WindowId};

use crate::diagnostics::{format_camera_report, log_vmd_summary};
use crate::fixtures::test_a_fixed;

pub fn run_viewer(initial_vmd: Option<PathBuf>, initial_frame: u32) -> Result<(), String> {
    let motion = match initial_vmd {
        Some(path) => match parse_vmd_camera_file(&path, ParseOptions::default()) {
            Ok(m) => {
                log_vmd_summary(&m);
                m
            }
            Err(e) => {
                error!("Failed to load VMD '{}': {e}", path.display());
                return Err(e.to_string());
            }
        },
        None => {
            info!("No VMD specified; loading built-in Test A (fixed camera) fixture");
            let bytes = encode_vmd_camera_bytes(&test_a_fixed());
            let mut m = parse_vmd_camera_bytes(&bytes, ParseOptions::default())
                .map_err(|e| e.to_string())?;
            m.source_name = Some("built-in: Test A (fixed)".to_string());
            log_vmd_summary(&m);
            m
        }
    };

    let event_loop = EventLoop::new().map_err(|e| format!("failed to create event loop: {e}"))?;
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = ViewerApp::new(motion, initial_frame);
    event_loop
        .run_app(&mut app)
        .map_err(|e| format!("event loop error: {e}"))
}

struct GpuState {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    adapter_info: wgpu::AdapterInfo,
    config: wgpu::SurfaceConfiguration,
    scene: SceneRenderer,
}

struct ViewerApp {
    gpu: Option<GpuState>,
    engine: CameraEngine,
    motion: VmdCameraMotion,
    current_frame: u32,
    playing: bool,
    play_anchor_time: Instant,
    play_anchor_frame: u32,
    modifiers: ModifiersState,
    last_error: Option<String>,
}

impl ViewerApp {
    fn new(motion: VmdCameraMotion, initial_frame: u32) -> Self {
        Self {
            gpu: None,
            engine: CameraEngine::default(),
            motion,
            current_frame: initial_frame,
            playing: false,
            play_anchor_time: Instant::now(),
            play_anchor_frame: initial_frame,
            modifiers: ModifiersState::empty(),
            last_error: None,
        }
    }

    fn load_vmd_path(&mut self, path: &Path) {
        match parse_vmd_camera_file(path, ParseOptions::default()) {
            Ok(m) => {
                log_vmd_summary(&m);
                self.current_frame = m.first_frame().unwrap_or(0);
                self.playing = false;
                self.motion = m;
                self.last_error = None;
                self.update_window_title();
            }
            Err(e) => {
                error!("VMD load error (viewer stays alive): {e}");
                self.last_error = Some(e.to_string());
                self.update_window_title();
            }
        }
    }

    fn update_window_title(&self) {
        let Some(gpu) = &self.gpu else { return };
        let name = self.motion.source_name.as_deref().unwrap_or("VMD");
        let last = self.motion.last_frame().unwrap_or(0);
        let state_str = if self.playing { "PLAY" } else { "PAUSE" };
        let title = if let Some(err) = &self.last_error {
            format!("Lucid-Stage | ERROR: {err}")
        } else if let Some(cam) = self.engine.evaluate_frame(
            &self.motion,
            self.current_frame,
            gpu.config.width,
            gpu.config.height,
        ) {
            format!(
                "Lucid-Stage | {name} | Frame {}/{last} [{state_str}] | FOV {:.1}° | {} | [Space:Play ←/→:Step P:PNG L:Log Drop:VMD]",
                self.current_frame,
                cam.state.fov_deg,
                if cam.state.perspective { "Persp" } else { "Ortho" }
            )
        } else {
            format!("Lucid-Stage | {name} | Frame {}", self.current_frame)
        };
        gpu.window.set_title(&title);
    }

    fn capture_current_frame_png(&self) {
        let Some(gpu) = &self.gpu else { return };
        let width = 1920;
        let height = 1080;
        let Some(cam) = self
            .engine
            .evaluate_frame(&self.motion, self.current_frame, width, height)
        else {
            return;
        };
        let out_path = frame_png_path(Path::new("output"), u64::from(self.current_frame));
        let offscreen = OffscreenPngRenderer::from_device(
            gpu.device.clone(),
            gpu.queue.clone(),
            gpu.adapter_info.clone(),
            width,
            height,
        );
        match offscreen.render_to_png(&cam, &out_path) {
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
            println!("{}", format_camera_report(&cam, w, h));
        }
    }

    fn render_frame(&mut self) {
        if self.playing {
            let elapsed = self.play_anchor_time.elapsed().as_secs_f64();
            let pos = TimelinePosition::from_seconds(elapsed, 30, 1);
            let max_frame = self.motion.last_frame().unwrap_or(0);
            let next = self.play_anchor_frame.saturating_add(pos.frame as u32);
            if next > max_frame && max_frame > 0 {
                self.current_frame = max_frame;
                self.playing = false;
            } else {
                self.current_frame = next;
            }
            self.update_window_title();
        }

        let Some(gpu) = &self.gpu else { return };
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

        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("viewer_encoder"),
            });
        gpu.scene.render_to_view(&gpu.queue, &mut encoder, &view, &cam);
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
            .with_title("Lucid-Stage | MMD Camera VMD Viewer")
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

        let scene = SceneRenderer::new(&device, format, config.width, config.height);

        self.gpu = Some(GpuState {
            window,
            surface,
            device,
            queue,
            adapter_info,
            config,
            scene,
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
                    gpu.scene.resize(&gpu.device, new_size.width, new_size.height);
                }
            }
            WindowEvent::DroppedFile(path) => {
                self.load_vmd_path(&path);
            }
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed =>
            {
                let step = if self.modifiers.shift_key() { 10 } else { 1 };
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
                        self.current_frame = self.motion.last_frame().unwrap_or(0);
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
