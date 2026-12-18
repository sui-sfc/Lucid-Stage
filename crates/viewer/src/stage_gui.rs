//! Stage プレビュー（winit + wgpu）。書き出しと同じ `StageSession` と `StageRenderer` で描く。
//!
//! 操作: Space 再生/停止 / ←→ 1 秒移動（Shift で 10 秒）/ Home 先頭 / Y 歌詞オン・オフ / M モデル表示 / Esc 終了

use std::sync::Arc;
use std::time::Instant;

use renderer::stage::{StageFrame, StageRenderer};
use tracing::{info, warn};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use winit::window::{Window, WindowId};

use crate::audio::AudioOut;
use crate::stage::StageSession;

struct Gpu {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    renderer: StageRenderer,
}

struct App {
    session: StageSession,
    gpu: Option<Gpu>,
    audio: Option<AudioOut>,
    t: f64,
    playing: bool,
    anchor: (Instant, f64),
    lyrics_on: bool,
    modifiers: ModifiersState,
    last_title: Instant,
}

pub fn run(session: StageSession, start: f64) -> Result<(), String> {
    let audio = session.audio.as_ref().and_then(|a| {
        match AudioOut::new(a.samples.clone(), a.channels, a.sample_rate) {
            Ok(o) => Some(o),
            Err(e) => {
                warn!("音声を再生できません（映像のみ）: {e}");
                None
            }
        }
    });
    let lyrics_on = session.project.lyrics.mode != stage_director::LyricsMode::Off;
    let event_loop = EventLoop::new().map_err(|e| e.to_string())?;
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = App {
        session,
        gpu: None,
        audio,
        t: start,
        playing: false,
        anchor: (Instant::now(), start),
        lyrics_on,
        modifiers: ModifiersState::empty(),
        last_title: Instant::now(),
    };
    event_loop.run_app(&mut app).map_err(|e| e.to_string())
}

impl App {
    fn now(&self) -> f64 {
        match (&self.audio, self.playing) {
            (Some(a), true) => a.seconds(),
            (None, true) => self.anchor.1 + self.anchor.0.elapsed().as_secs_f64(),
            _ => self.t,
        }
    }

    fn seek(&mut self, t: f64) {
        self.t = t.clamp(0.0, self.session.duration);
        self.anchor = (Instant::now(), self.t);
        if let Some(a) = &self.audio {
            a.seek(self.t);
        }
    }

    fn set_playing(&mut self, on: bool) {
        self.t = self.now();
        self.playing = on;
        self.seek(self.t);
        if let Some(a) = &self.audio {
            a.set_playing(on);
        }
    }

    fn title(&self) {
        let Some(g) = &self.gpu else { return };
        let s = self.session.script.section_at(self.t);
        g.window.set_title(&format!(
            "Lucid Stage | {:02}:{:05.2} / {:02}:{:02} | {:?}{} | 出力 {:.2} | 歌詞 {} {}",
            (self.t / 60.0) as u32,
            self.t % 60.0,
            (self.session.duration / 60.0) as u32,
            (self.session.duration % 60.0) as u32,
            s.kind,
            if s.finale { " (ラスサビ)" } else { "" },
            self.session.script.power(self.t),
            if self.lyrics_on { "ON" } else { "OFF" },
            if self.playing { "▶" } else { "❚❚" },
        ));
    }

    fn draw(&mut self) {
        self.t = self.now();
        if self.t >= self.session.duration {
            self.set_playing(false);
        }
        if self.last_title.elapsed().as_millis() > 200 {
            self.title();
            self.last_title = Instant::now();
        }
        let Some(g) = &mut self.gpu else { return };
        let tex = match g.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t)
            | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Outdated => {
                g.surface.configure(&g.device, &g.config);
                return;
            }
            _ => return,
        };
        let view = tex.texture.create_view(&Default::default());
        let fd = self
            .session
            .frame(self.t, self.lyrics_on, &mut g.renderer, &g.device, &g.queue);
        let frame = StageFrame {
            camera: &fd.camera,
            time: self.t as f32,
            look: fd.look,
            model: fd.pose,
            safe_rect: fd.safe_rect,
            lyrics: &fd.lyrics,
        };
        let mut enc = g.device.create_command_encoder(&Default::default());
        g.renderer
            .render(&g.device, &g.queue, &mut enc, &view, &frame);
        g.queue.submit(Some(enc.finish()));
        g.window.pre_present_notify();
        g.queue.present(tex);
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("Lucid Stage")
            .with_inner_size(LogicalSize::new(1280.0, 720.0));
        let window = Arc::new(event_loop.create_window(attrs).expect("window"));
        let instance = wgpu::Instance::default();
        let surface = instance.create_surface(window.clone()).expect("surface");
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .expect("no GPU adapter");
        info!(adapter = %adapter.get_info().name, "プレビュー GPU");
        let (device, queue) =
            pollster::block_on(adapter.request_device(&Default::default())).expect("device");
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
        let mut renderer = StageRenderer::new(
            &device,
            format,
            config.width,
            config.height,
            &self.session.layout,
        );
        self.session.attach(&device, &queue, &mut renderer);
        self.gpu = Some(Gpu {
            window,
            surface,
            device,
            queue,
            config,
            renderer,
        });
        self.title();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::ModifiersChanged(m) => self.modifiers = m.state(),
            WindowEvent::Resized(s) if s.width > 0 && s.height > 0 => {
                if let Some(g) = &mut self.gpu {
                    g.config.width = s.width;
                    g.config.height = s.height;
                    g.surface.configure(&g.device, &g.config);
                    g.renderer.resize(&g.device, s.width, s.height);
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let step = if self.modifiers.shift_key() {
                    10.0
                } else {
                    1.0
                };
                let PhysicalKey::Code(code) = event.physical_key else {
                    return;
                };
                match code {
                    KeyCode::Space => self.set_playing(!self.playing),
                    KeyCode::ArrowRight => {
                        let t = self.now() + step;
                        self.seek(t);
                    }
                    KeyCode::ArrowLeft => {
                        let t = self.now() - step;
                        self.seek(t);
                    }
                    KeyCode::Home => self.seek(0.0),
                    KeyCode::KeyY => self.lyrics_on = !self.lyrics_on,
                    KeyCode::KeyM => {
                        self.session.show_model =
                            !self.session.show_model && self.session.model.is_some();
                        if let Some(g) = &mut self.gpu {
                            self.session.attach(&g.device, &g.queue, &mut g.renderer);
                        }
                    }
                    KeyCode::Escape => event_loop.exit(),
                    _ => {}
                }
                self.title();
            }
            WindowEvent::RedrawRequested => self.draw(),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(g) = &self.gpu {
            g.window.request_redraw();
        }
    }
}
