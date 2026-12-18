//! Lucid Stage: 3D 都市背景生成・カメラ VMD プレビュー・PNG 連番・MP4 書き出し・自動カメラ生成ツール
//!
//! サブコマンド:
//! - `view ...`              : 3D ステージプレビュー（SCAN CITY / P0 検証シーン / シルエット / 歌詞）
//! - `analyze ...`           : 音声・LRC 曲解析と JSON キャッシュ生成
//! - `auto-camera ...`       : 曲構造連動カメラ自動生成＋VMD 書き出し＋ラウンドトリップ検証
//! - `export-mp4 ...`        : MP4 書き出し（歌詞 ON / OFF / 両版一括・任意音声 mux 対応）
//! - `render ...`            : PNG 連番出力（P0 検証シーン・P1 SCAN CITY 両対応）
//! - `inspect ...`           : カメラ状態・Projection Matrix・基準点スクリーン座標の数値ダンプ
//! - `generate-fixtures ...` : 検証用テストカメラ VMD (Test A〜E) 生成
//!
//! モデル込みステージ（PMX 描画、PR #3）:
//! - `stage <project.toml>`                 : プレビュー（音声付き）
//! - `export <project.toml> [...]`          : MP4 書き出し（歌詞オン/オフ/両方、背景のみ、PNG 連番）
//! - `gen-camera <project.toml> --out <vmd>`: 曲解析からカメラを自動生成して VMD で書き出す
//! - `new-project <path>`                   : プロジェクトの雛形を作る
//! - `inspect-pmx <file>`                   : PMX の中身を表示
//! - `generate-stage-demo --out <dir>`      : 合成素材のデモ一式（棒人形・ダンス・合成曲・LRC）

mod audio;
mod diagnostics;
mod export;
mod fixtures;
mod gui;
mod stage;
mod stage_gui;

use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use camera_engine::{
    AutoCameraConfig, CameraEngine, KeyframeAdjustment, TimelinePosition, apply_manual_adjustments,
    generate_auto_camera, verify_vmd_roundtrip,
};
use renderer::{
    LyricsExportMode, Mp4Backend, Mp4ExportConfig, OffscreenPngRenderer, Pcm16Audio, SceneMode,
    StageRenderOptions, StageTheme, dual_lyrics_mp4_paths, frame_png_path, open_mp4_sink,
};
use stage_score::{StageScore, decode_audio_file, load_lrc_file, load_or_analyze_score};
use tracing::{error, info};
use vmd_core::{
    ParseOptions, VmdCameraMotion, encode_vmd_camera_bytes, parse_vmd_camera_bytes,
    parse_vmd_camera_file, write_vmd_camera_file,
};

use crate::diagnostics::{format_camera_report, log_vmd_summary};
use crate::gui::ViewerLaunchConfig;

const DEFAULT_CACHE_DIR: &str = ".lucid-stage-cache";

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        return match gui::run_viewer(ViewerLaunchConfig::default()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                error!("{e}");
                ExitCode::FAILURE
            }
        };
    }

    let result = match args[0].as_str() {
        "view" => cmd_view(&args[1..]),
        "analyze" => cmd_analyze(&args[1..]),
        "auto-camera" => cmd_auto_camera(&args[1..]),
        "export-mp4" => cmd_export_mp4(&args[1..]),
        "render" => cmd_render(&args[1..]),
        "inspect" => cmd_inspect(&args[1..]),
        "generate-fixtures" => cmd_generate_fixtures(&args[1..]),
        "stage" => cmd_stage(&args[1..]),
        "export" => cmd_export(&args[1..]),
        "gen-camera" => cmd_gen_camera(&args[1..]),
        "new-project" => cmd_new_project(&args[1..]),
        "inspect-pmx" => cmd_inspect_pmx(&args[1..]),
        "generate-stage-demo" => cmd_stage_demo(&args[1..]),
        "-h" | "--help" | "help" => {
            print_usage();
            Ok(())
        }
        other => {
            let p = PathBuf::from(other);
            if p.extension().is_some_and(|e| e == "toml") && p.exists() {
                cmd_stage(&args[..1])
            } else if p.exists() {
                gui::run_viewer(ViewerLaunchConfig {
                    vmd: Some(p),
                    ..Default::default()
                })
            } else {
                print_usage();
                Err(format!("unknown command or missing file: {other}"))
            }
        }
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            error!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn print_usage() {
    eprintln!(
        "\
Lucid Stage (P1: SCAN CITY 3D Stage Background Generator & Camera VMD Tool)

Usage:
  lucid-stage [view] [vmd_path] [--audio <path>] [--lrc <path>] [--auto-camera] [--frame N]
                     [--scene city|debug] [--theme mirai|cyan|violet|amber]
                     [--max-luma 0.58] [--lyrics on|off] [--silhouette]
  lucid-stage analyze --audio <path> [--lrc <path>] [--cache-dir .lucid-stage-cache]
  lucid-stage auto-camera --audio <path> --out <camera.vmd> [--lrc <path>]
                          [--adjust idx:dx,dy,dz:dd:fov ...]
  lucid-stage export-mp4 --out <path.mp4> (--vmd <path> | --auto-camera)
                         [--audio <path>] [--lrc <path>] [--lyrics on|off|both]
                         [--silhouette] [--scene city|debug] [--theme mirai|cyan|violet|amber]
                         [--max-luma 0.58] [--width 1920] [--height 1080] [--fps 30]
                         [--mux-audio] [--encoder auto|ffmpeg] [--start N] [--end M]
  lucid-stage render --out <dir> (--vmd <path> | --auto-camera)
                     [--audio <path>] [--lrc <path>] [--scene city|debug]
                     [--theme mirai|cyan|violet|amber] [--max-luma 0.58]
                     [--lyrics on|off] [--silhouette] [--start N] [--end M]
                     [--width 1920] [--height 1080] [--fps 30]
  lucid-stage inspect --vmd <path> [--frame N] [--width 1920] [--height 1080]
  lucid-stage generate-fixtures --out <dir>

Model stage (PMX, project.toml):
  lucid-stage stage <project.toml> [--start SEC]
  lucid-stage export <project.toml> [--out file.mp4] [--lyrics on|off|both] [--start SEC] [--end SEC]
                     [--width 1920 --height 1080 --fps 30] [--no-model] [--encoder auto|mf|ffmpeg] [--png-dir DIR]
  lucid-stage gen-camera <project.toml> --out camera.vmd
  lucid-stage new-project <project.toml>
  lucid-stage inspect-pmx <model.pmx>
  lucid-stage generate-stage-demo --out <dir>
"
    );
}

fn cmd_view(args: &[String]) -> Result<(), String> {
    let mut cfg = ViewerLaunchConfig::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--frame" => {
                i += 1;
                cfg.initial_frame = parse_u32(args.get(i), "--frame")?;
            }
            "--vmd" => {
                i += 1;
                cfg.vmd = Some(PathBuf::from(require_arg(args.get(i), "--vmd")?));
            }
            "--audio" => {
                i += 1;
                cfg.audio = Some(PathBuf::from(require_arg(args.get(i), "--audio")?));
            }
            "--lrc" => {
                i += 1;
                cfg.lrc = Some(PathBuf::from(require_arg(args.get(i), "--lrc")?));
            }
            "--cache-dir" => {
                i += 1;
                cfg.cache_dir = PathBuf::from(require_arg(args.get(i), "--cache-dir")?);
            }
            "--auto-camera" => {
                cfg.auto_camera = true;
            }
            "--scene" => {
                i += 1;
                let s = require_arg(args.get(i), "--scene")?;
                cfg.render_options.scene_mode =
                    SceneMode::parse(s).ok_or_else(|| format!("unknown --scene: {s}"))?;
            }
            "--theme" => {
                i += 1;
                let s = require_arg(args.get(i), "--theme")?;
                cfg.render_options.theme =
                    StageTheme::parse(s).ok_or_else(|| format!("unknown --theme: {s}"))?;
            }
            "--max-luma" => {
                i += 1;
                cfg.render_options.max_luma = parse_f32(args.get(i), "--max-luma")?;
            }
            "--lyrics" => {
                i += 1;
                let s = require_arg(args.get(i), "--lyrics")?;
                cfg.render_options.lyrics_enabled = match LyricsExportMode::parse(s) {
                    Some(LyricsExportMode::On) => true,
                    Some(LyricsExportMode::Off) => false,
                    _ => return Err(format!("--lyrics for view must be on|off, got '{s}'")),
                };
            }
            "--silhouette" => {
                cfg.render_options.silhouette_enabled = true;
            }
            s if !s.starts_with('-') && cfg.vmd.is_none() => {
                cfg.vmd = Some(PathBuf::from(s));
            }
            other => return Err(format!("unknown option for view: {other}")),
        }
        i += 1;
    }
    gui::run_viewer(cfg)
}

fn cmd_analyze(args: &[String]) -> Result<(), String> {
    let mut audio: Option<PathBuf> = None;
    let mut lrc: Option<PathBuf> = None;
    let mut cache_dir = PathBuf::from(DEFAULT_CACHE_DIR);

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--audio" => {
                i += 1;
                audio = Some(PathBuf::from(require_arg(args.get(i), "--audio")?));
            }
            "--lrc" => {
                i += 1;
                lrc = Some(PathBuf::from(require_arg(args.get(i), "--lrc")?));
            }
            "--cache-dir" => {
                i += 1;
                cache_dir = PathBuf::from(require_arg(args.get(i), "--cache-dir")?);
            }
            other => return Err(format!("unknown option for analyze: {other}")),
        }
        i += 1;
    }

    let audio_path = audio.ok_or_else(|| "missing required --audio <path>".to_string())?;
    let (score, cache_hit) =
        load_or_analyze_score(&audio_path, lrc.as_deref(), &cache_dir).map_err(|e| e.to_string())?;

    println!("=== StageScore Summary ===");
    println!("Title      : {}", score.title);
    println!("Cache hit  : {}", cache_hit);
    println!("Duration   : {:.2}s ({} frames @ 30fps)", score.duration, (score.duration * 30.0).round() as u32);
    println!("BPM        : {:.1} ({} beats)", score.bpm, score.beats.len());
    println!("Lyrics     : {} lines", score.lyrics.len());
    println!("Sections   : {}", score.sections.len());
    for (idx, s) in score.sections.iter().enumerate() {
        println!(
            "  [{idx:02}] {:6.1}s - {:6.1}s | {:<7} | energy={:.2} | budget_cap={:.2}{}",
            s.start,
            s.end,
            s.kind.label_str(),
            s.energy,
            s.budget_cap,
            if s.is_final_chorus { "  <-- FINAL CHORUS (MAX)" } else { "" }
        );
    }
    Ok(())
}

fn cmd_auto_camera(args: &[String]) -> Result<(), String> {
    let mut audio: Option<PathBuf> = None;
    let mut lrc: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut cache_dir = PathBuf::from(DEFAULT_CACHE_DIR);
    let mut adjustments: Vec<KeyframeAdjustment> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--audio" => {
                i += 1;
                audio = Some(PathBuf::from(require_arg(args.get(i), "--audio")?));
            }
            "--lrc" => {
                i += 1;
                lrc = Some(PathBuf::from(require_arg(args.get(i), "--lrc")?));
            }
            "--out" => {
                i += 1;
                out = Some(PathBuf::from(require_arg(args.get(i), "--out")?));
            }
            "--cache-dir" => {
                i += 1;
                cache_dir = PathBuf::from(require_arg(args.get(i), "--cache-dir")?);
            }
            "--adjust" => {
                i += 1;
                let spec = require_arg(args.get(i), "--adjust")?;
                adjustments.push(parse_adjustment_spec(spec)?);
            }
            other => return Err(format!("unknown option for auto-camera: {other}")),
        }
        i += 1;
    }

    let audio_path = audio.ok_or_else(|| "missing required --audio <path>".to_string())?;
    let out_path = out.ok_or_else(|| "missing required --out <camera.vmd>".to_string())?;

    let (score, _) =
        load_or_analyze_score(&audio_path, lrc.as_deref(), &cache_dir).map_err(|e| e.to_string())?;
    let engine = CameraEngine::default();
    let mut keyframes = generate_auto_camera(&score, AutoCameraConfig::default(), &engine);

    if !adjustments.is_empty() {
        apply_manual_adjustments(&mut keyframes, &adjustments);
    }

    let report = verify_vmd_roundtrip(&keyframes, &engine, 1920, 1080)?;
    write_vmd_camera_file(&out_path, &keyframes).map_err(|e| e.to_string())?;

    println!(
        "Generated auto-camera VMD: {} ({} keyframes)",
        out_path.display(),
        keyframes.len()
    );
    println!(
        "Roundtrip verification PASS: checked={}, max_pos_err={:.6}, max_fwd_err={:.6}, max_screen_err={:.4}px",
        report.checked_keyframes,
        report.max_position_err,
        report.max_forward_err,
        report.max_screen_px_err,
    );
    Ok(())
}

fn cmd_export_mp4(args: &[String]) -> Result<(), String> {
    let mut vmd: Option<PathBuf> = None;
    let mut audio: Option<PathBuf> = None;
    let mut lrc: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut auto_camera = false;
    let mut mux_audio = false;
    let mut cache_dir = PathBuf::from(DEFAULT_CACHE_DIR);
    let mut lyrics_mode = LyricsExportMode::On;
    let mut render_options = StageRenderOptions::default();
    let mut width = 1920u32;
    let mut height = 1080u32;
    let mut fps = 30u32;
    let mut start: Option<u32> = None;
    let mut end: Option<u32> = None;
    let mut backend = Mp4Backend::Auto;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--vmd" => {
                i += 1;
                vmd = Some(PathBuf::from(require_arg(args.get(i), "--vmd")?));
            }
            "--audio" => {
                i += 1;
                audio = Some(PathBuf::from(require_arg(args.get(i), "--audio")?));
            }
            "--lrc" => {
                i += 1;
                lrc = Some(PathBuf::from(require_arg(args.get(i), "--lrc")?));
            }
            "--out" => {
                i += 1;
                out = Some(PathBuf::from(require_arg(args.get(i), "--out")?));
            }
            "--cache-dir" => {
                i += 1;
                cache_dir = PathBuf::from(require_arg(args.get(i), "--cache-dir")?);
            }
            "--auto-camera" => auto_camera = true,
            "--mux-audio" => mux_audio = true,
            "--silhouette" => render_options.silhouette_enabled = true,
            "--lyrics" => {
                i += 1;
                let s = require_arg(args.get(i), "--lyrics")?;
                lyrics_mode = LyricsExportMode::parse(s)
                    .ok_or_else(|| format!("unknown --lyrics: {s} (expected on|off|both)"))?;
            }
            "--scene" => {
                i += 1;
                let s = require_arg(args.get(i), "--scene")?;
                render_options.scene_mode =
                    SceneMode::parse(s).ok_or_else(|| format!("unknown --scene: {s}"))?;
            }
            "--theme" => {
                i += 1;
                let s = require_arg(args.get(i), "--theme")?;
                render_options.theme =
                    StageTheme::parse(s).ok_or_else(|| format!("unknown --theme: {s}"))?;
            }
            "--max-luma" => {
                i += 1;
                render_options.max_luma = parse_f32(args.get(i), "--max-luma")?;
            }
            "--width" => {
                i += 1;
                width = parse_u32(args.get(i), "--width")?;
            }
            "--height" => {
                i += 1;
                height = parse_u32(args.get(i), "--height")?;
            }
            "--fps" => {
                i += 1;
                fps = parse_u32(args.get(i), "--fps")?.max(1);
            }
            "--start" => {
                i += 1;
                start = Some(parse_u32(args.get(i), "--start")?);
            }
            "--end" => {
                i += 1;
                end = Some(parse_u32(args.get(i), "--end")?);
            }
            "--encoder" => {
                i += 1;
                let s = require_arg(args.get(i), "--encoder")?;
                backend = match s.to_ascii_lowercase().as_str() {
                    "auto" => Mp4Backend::Auto,
                    "ffmpeg" => Mp4Backend::Ffmpeg,
                    #[cfg(windows)]
                    "mf" | "media-foundation" => Mp4Backend::MediaFoundation,
                    _ => return Err(format!("unknown --encoder: {s}")),
                };
            }
            other => return Err(format!("unknown option for export-mp4: {other}")),
        }
        i += 1;
    }

    let out_path = out.ok_or_else(|| "missing required --out <path.mp4>".to_string())?;
    let engine = CameraEngine::default();
    let (score, motion) = load_score_and_motion(
        vmd.as_deref(),
        audio.as_deref(),
        lrc.as_deref(),
        auto_camera,
        &cache_dir,
        &engine,
    )?;

    let total_frames = compute_end_frame(&score, &motion, fps);
    let start_frame = start.unwrap_or(0);
    let end_frame = end.unwrap_or(total_frames);
    if end_frame < start_frame {
        return Err(format!("--end ({end_frame}) must be >= --start ({start_frame})"));
    }

    let pcm_audio = if mux_audio {
        if let Some(ap) = &audio {
            let decoded = decode_audio_file(ap).map_err(|e| e.to_string())?;
            Some(Pcm16Audio {
                sample_rate: decoded.sample_rate,
                channels: decoded.channels,
                samples: decoded.to_pcm16(),
            })
        } else {
            None
        }
    } else {
        None
    };

    let mp4_cfg = Mp4ExportConfig {
        width,
        height,
        fps,
        bitrate: if width >= 3840 { 42_000_000 } else { 16_000_000 },
        backend,
        audio_path: if mux_audio { audio } else { None },
        pcm_audio,
    };

    let mut offscreen = pollster::block_on(OffscreenPngRenderer::new_headless(width, height))
        .map_err(|e| e.to_string())?;

    let jobs: Vec<(PathBuf, bool)> = match lyrics_mode {
        LyricsExportMode::On => vec![(out_path, true)],
        LyricsExportMode::Off => vec![(out_path, false)],
        LyricsExportMode::Both => {
            let (on_path, off_path) = dual_lyrics_mp4_paths(&out_path);
            vec![(on_path, true), (off_path, false)]
        }
    };

    for (job_path, lyrics_on) in jobs {
        let mut opts = render_options;
        opts.lyrics_enabled = lyrics_on;
        info!(
            out = %job_path.display(),
            lyrics = lyrics_on,
            start_frame,
            end_frame,
            width,
            height,
            fps,
            "Starting MP4 export"
        );
        let mut sink = open_mp4_sink(&job_path, &mp4_cfg).map_err(|e| e.to_string())?;
        for f in start_frame..=end_frame {
            let pos = TimelinePosition::new(u64::from(f), fps, 1);
            let cam = engine
                .evaluate_timeline(&motion, pos, width, height)
                .ok_or_else(|| format!("no camera state at frame {f}"))?;
            let cue = score.evaluate_cue(pos.to_seconds());
            let rgba = offscreen
                .render_stage_rgba8(&cam, &cue, opts)
                .map_err(|e| e.to_string())?;
            sink.write_rgba_frame(&rgba).map_err(|e| e.to_string())?;
        }
        sink.finish().map_err(|e| e.to_string())?;
        info!(
            out = %job_path.display(),
            frames = end_frame - start_frame + 1,
            "Completed MP4 export"
        );
    }

    Ok(())
}

fn cmd_render(args: &[String]) -> Result<(), String> {
    let mut vmd: Option<PathBuf> = None;
    let mut audio: Option<PathBuf> = None;
    let mut lrc: Option<PathBuf> = None;
    let mut out_dir: Option<PathBuf> = None;
    let mut auto_camera = false;
    let mut cache_dir = PathBuf::from(DEFAULT_CACHE_DIR);
    // P0 互換: --scene 未指定かつ --audio 未指定の場合は P0 と同じく DebugVerification でも良いが、
    // P1 では明示指定または --audio 指定で ScanCity に切り替え可能にする（既定は DebugVerification にして P0 CLI と完全互換）
    let mut scene_explicit = false;
    let mut render_options = StageRenderOptions {
        scene_mode: SceneMode::DebugVerification,
        ..Default::default()
    };
    let mut start: Option<u32> = None;
    let mut end: Option<u32> = None;
    let mut width: u32 = 1920;
    let mut height: u32 = 1080;
    let mut fps: u32 = 30;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--vmd" => {
                i += 1;
                vmd = Some(PathBuf::from(require_arg(args.get(i), "--vmd")?));
            }
            "--audio" => {
                i += 1;
                audio = Some(PathBuf::from(require_arg(args.get(i), "--audio")?));
            }
            "--lrc" => {
                i += 1;
                lrc = Some(PathBuf::from(require_arg(args.get(i), "--lrc")?));
            }
            "--out" => {
                i += 1;
                out_dir = Some(PathBuf::from(require_arg(args.get(i), "--out")?));
            }
            "--cache-dir" => {
                i += 1;
                cache_dir = PathBuf::from(require_arg(args.get(i), "--cache-dir")?);
            }
            "--auto-camera" => auto_camera = true,
            "--scene" => {
                i += 1;
                let s = require_arg(args.get(i), "--scene")?;
                render_options.scene_mode =
                    SceneMode::parse(s).ok_or_else(|| format!("unknown --scene: {s}"))?;
                scene_explicit = true;
            }
            "--theme" => {
                i += 1;
                let s = require_arg(args.get(i), "--theme")?;
                render_options.theme =
                    StageTheme::parse(s).ok_or_else(|| format!("unknown --theme: {s}"))?;
            }
            "--max-luma" => {
                i += 1;
                render_options.max_luma = parse_f32(args.get(i), "--max-luma")?;
            }
            "--lyrics" => {
                i += 1;
                let s = require_arg(args.get(i), "--lyrics")?;
                render_options.lyrics_enabled = match LyricsExportMode::parse(s) {
                    Some(LyricsExportMode::On) => true,
                    Some(LyricsExportMode::Off) => false,
                    _ => return Err(format!("--lyrics for render must be on|off, got '{s}'")),
                };
            }
            "--silhouette" => render_options.silhouette_enabled = true,
            "--start" => {
                i += 1;
                start = Some(parse_u32(args.get(i), "--start")?);
            }
            "--end" => {
                i += 1;
                end = Some(parse_u32(args.get(i), "--end")?);
            }
            "--width" => {
                i += 1;
                width = parse_u32(args.get(i), "--width")?;
            }
            "--height" => {
                i += 1;
                height = parse_u32(args.get(i), "--height")?;
            }
            "--fps" => {
                i += 1;
                fps = parse_u32(args.get(i), "--fps")?.max(1);
            }
            other => return Err(format!("unknown option for render: {other}")),
        }
        i += 1;
    }

    if !scene_explicit && (audio.is_some() || lrc.is_some() || auto_camera) {
        render_options.scene_mode = SceneMode::ScanCity;
    }

    let out_dir = out_dir.ok_or_else(|| "missing required --out <dir>".to_string())?;
    let engine = CameraEngine::default();
    let (score, motion) = load_score_and_motion(
        vmd.as_deref(),
        audio.as_deref(),
        lrc.as_deref(),
        auto_camera,
        &cache_dir,
        &engine,
    )?;

    let start_frame = start.unwrap_or_else(|| motion.first_frame().unwrap_or(0));
    let end_frame = end.unwrap_or_else(|| compute_end_frame(&score, &motion, fps));
    if end_frame < start_frame {
        return Err(format!("--end ({end_frame}) must be >= --start ({start_frame})"));
    }

    let mut renderer = pollster::block_on(OffscreenPngRenderer::new_headless(width, height))
        .map_err(|e| e.to_string())?;

    info!(
        start_frame,
        end_frame,
        width,
        height,
        fps,
        scene = ?render_options.scene_mode,
        out_dir = %out_dir.display(),
        backend = ?renderer.adapter_info().backend,
        "Starting PNG sequence render"
    );

    for frame in start_frame..=end_frame {
        let pos = TimelinePosition::new(u64::from(frame), fps, 1);
        let cam = engine
            .evaluate_timeline(&motion, pos, width, height)
            .ok_or_else(|| format!("no camera state available at frame {frame}"))?;
        let cue = score.evaluate_cue(pos.to_seconds());
        let path = frame_png_path(&out_dir, u64::from(frame));
        renderer
            .render_stage_to_png(&cam, &cue, render_options, &path)
            .map_err(|e| e.to_string())?;
    }

    info!(
        rendered_frames = (end_frame - start_frame + 1),
        out_dir = %out_dir.display(),
        "Completed PNG sequence render"
    );
    Ok(())
}

fn cmd_inspect(args: &[String]) -> Result<(), String> {
    let mut vmd: Option<PathBuf> = None;
    let mut frame: u32 = 0;
    let mut width: u32 = 1920;
    let mut height: u32 = 1080;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--vmd" => {
                i += 1;
                vmd = Some(PathBuf::from(require_arg(args.get(i), "--vmd")?));
            }
            "--frame" => {
                i += 1;
                frame = parse_u32(args.get(i), "--frame")?;
            }
            "--width" => {
                i += 1;
                width = parse_u32(args.get(i), "--width")?;
            }
            "--height" => {
                i += 1;
                height = parse_u32(args.get(i), "--height")?;
            }
            other => return Err(format!("unknown option for inspect: {other}")),
        }
        i += 1;
    }

    let vmd_path = vmd.ok_or_else(|| "missing required --vmd <path>".to_string())?;
    let motion =
        parse_vmd_camera_file(&vmd_path, ParseOptions::default()).map_err(|e| e.to_string())?;
    log_vmd_summary(&motion);

    let engine = CameraEngine::default();
    let cam = engine
        .evaluate_frame(&motion, frame, width, height)
        .ok_or_else(|| format!("no camera state available at frame {frame}"))?;

    println!("{}", format_camera_report(&cam, width, height));
    Ok(())
}

fn cmd_generate_fixtures(args: &[String]) -> Result<(), String> {
    let mut out_dir: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" => {
                i += 1;
                out_dir = Some(PathBuf::from(require_arg(args.get(i), "--out")?));
            }
            other => return Err(format!("unknown option for generate-fixtures: {other}")),
        }
        i += 1;
    }

    let out_dir = out_dir.unwrap_or_else(|| PathBuf::from("fixtures"));
    let written = fixtures::write_all_fixtures(&out_dir).map_err(|e| e.to_string())?;
    for p in written {
        info!("Generated fixture: {}", p.display());
    }
    Ok(())
}

fn load_project(args: &[String]) -> Result<stage_director::Project, String> {
    let path = args
        .first()
        .filter(|a| !a.starts_with('-'))
        .ok_or("project.toml を指定してください")?;
    stage_director::Project::load(std::path::Path::new(path)).map_err(|e| format!("{e:#}"))
}

/// `--key value` を探す。
fn opt<'a>(args: &'a [String], key: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == key)
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

fn opt_f64(args: &[String], key: &str) -> Result<Option<f64>, String> {
    opt(args, key)
        .map(|v| {
            v.parse::<f64>()
                .map_err(|_| format!("{key} の値が不正です: {v}"))
        })
        .transpose()
}

fn cmd_stage(args: &[String]) -> Result<(), String> {
    let project = load_project(args)?;
    let start = opt_f64(args, "--start")?.unwrap_or(0.0);
    let session = stage::StageSession::load(project)?;
    stage_gui::run(session, start)
}

fn cmd_export(args: &[String]) -> Result<(), String> {
    let mut project = load_project(args)?;
    let e = &mut project.export;
    if let Some(v) = opt(args, "--width") {
        e.width = v.parse().map_err(|_| "--width")?;
    }
    if let Some(v) = opt(args, "--height") {
        e.height = v.parse().map_err(|_| "--height")?;
    }
    if let Some(v) = opt(args, "--fps") {
        e.fps = v.parse().map_err(|_| "--fps")?;
    }
    if let Some(v) = opt(args, "--encoder") {
        e.encoder = v.to_string();
    }
    if let Some(v) = opt_f64(args, "--start")? {
        e.start = v;
    }
    if let Some(v) = opt_f64(args, "--end")? {
        e.end = Some(v);
    }
    if let Some(v) = opt(args, "--lyrics") {
        project.lyrics.mode = match v {
            "on" => stage_director::LyricsMode::On,
            "off" => stage_director::LyricsMode::Off,
            "both" => stage_director::LyricsMode::Both,
            _ => return Err(format!("--lyrics は on / off / both: {v}")),
        };
    }
    let out = opt(args, "--out")
        .map(PathBuf::from)
        .unwrap_or_else(|| project.resolve(&project.export.out));
    let png_dir = opt(args, "--png-dir").map(PathBuf::from);
    let no_model = args.iter().any(|a| a == "--no-model");
    let ex = project.export.clone();
    let mode = project.lyrics.mode;

    let mut session = stage::StageSession::load(project)?;
    if no_model {
        session.show_model = false;
    }
    let end = ex.end.unwrap_or(session.duration).min(session.duration);
    if end <= ex.start {
        return Err(format!(
            "書き出す範囲が空です ({:.2}..{end:.2} 秒)",
            ex.start
        ));
    }
    let mut off = pollster::block_on(renderer::stage::StageOffscreen::new_headless(
        ex.width,
        ex.height,
        &session.layout,
    ))
    .map_err(|e| e.to_string())?;
    info!(adapter = %off.adapter_info.name, backend = ?off.adapter_info.backend, "書き出し GPU");
    session.attach(&off.device.clone(), &off.queue.clone(), &mut off.renderer);

    let variants: Vec<(bool, PathBuf)> = match mode {
        stage_director::LyricsMode::On => vec![(true, out.clone())],
        stage_director::LyricsMode::Off => vec![(false, out.clone())],
        stage_director::LyricsMode::Both => {
            let stem = out
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "stage".into());
            let ext = out
                .extension()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "mp4".into());
            vec![
                (true, out.with_file_name(format!("{stem}_lyrics.{ext}"))),
                (false, out.with_file_name(format!("{stem}_nolyrics.{ext}"))),
            ]
        }
    };
    for (lyrics, path) in variants {
        let png = png_dir.as_ref().map(|d| {
            if mode == stage_director::LyricsMode::Both {
                d.join(if lyrics { "lyrics" } else { "nolyrics" })
            } else {
                d.clone()
            }
        });
        info!(out = %png.as_ref().unwrap_or(&path).display(), lyrics, start = ex.start, end, "書き出し開始");
        let o = export::ExportOptions {
            out: path,
            start: ex.start,
            end,
            fps: ex.fps,
            lyrics,
            encoder: ex.encoder.clone(),
            bitrate_mbps: ex.bitrate_mbps,
            png_dir: png,
        };
        let mut last = std::time::Instant::now();
        export::export(&mut session, &mut off, &o, |done, total| {
            if last.elapsed().as_secs_f32() > 2.0 || done == total {
                info!(
                    "{done}/{total} フレーム ({:.0}%)",
                    done as f64 * 100.0 / total as f64
                );
                last = std::time::Instant::now();
            }
        })?;
    }
    Ok(())
}

fn cmd_gen_camera(args: &[String]) -> Result<(), String> {
    let mut project = load_project(args)?;
    let out = PathBuf::from(opt(args, "--out").ok_or("--out camera.vmd を指定してください")?);
    project.camera.auto = true;
    let session = stage::StageSession::load(project)?;
    let bytes = vmd_core::encode_vmd_camera_bytes(&session.camera.keyframes);
    std::fs::write(&out, &bytes).map_err(|e| e.to_string())?;
    // 書き出した VMD を読み戻して一致を確かめる
    let back = vmd_core::parse_vmd_camera_file(&out, ParseOptions::default())
        .map_err(|e| e.to_string())?;
    if back.keyframes != session.camera.keyframes {
        return Err("書き出した VMD を読み戻した結果が一致しません".into());
    }
    info!(keys = back.keyframes.len(), out = %out.display(), "自動カメラを書き出しました（読み戻し一致）");
    Ok(())
}

fn cmd_new_project(args: &[String]) -> Result<(), String> {
    let path = PathBuf::from(
        args.first()
            .ok_or("作るプロジェクトファイルのパスを指定してください")?,
    );
    if path.exists() {
        return Err(format!("既にあります: {}", path.display()));
    }
    std::fs::write(&path, stage_director::Project::template()).map_err(|e| e.to_string())?;
    info!("プロジェクトの雛形を作りました: {}", path.display());
    Ok(())
}

fn cmd_inspect_pmx(args: &[String]) -> Result<(), String> {
    let path = args.first().ok_or("PMX ファイルを指定してください")?;
    let m = model_engine::parse_pmx_file(path).map_err(|e| e.to_string())?;
    let (lo, hi) = m.bounds();
    println!("{} ({}) PMX {:.1}", m.name, m.name_en, m.version);
    println!(
        "頂点 {} / 面 {} / 材質 {} / ボーン {} / モーフ {} / 剛体 {}",
        m.vertices.len(),
        m.indices.len() / 3,
        m.materials.len(),
        m.bones.len(),
        m.morphs.len(),
        m.rigid_bodies.len()
    );
    println!(
        "身長 {:.2} (MMD 単位)  範囲 {lo:.2} .. {hi:.2}",
        hi.y - lo.y
    );
    println!(
        "IK: {}",
        m.bones
            .iter()
            .filter(|b| b.ik.is_some())
            .map(|b| b.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
    println!(
        "付与: {} 本 / 物理ボーン: {} 本",
        m.bones.iter().filter(|b| b.inherit.is_some()).count(),
        m.rigid_bodies
            .iter()
            .filter(|r| r.mode != model_engine::pmx::RigidMode::FollowBone)
            .count()
    );
    println!("テクスチャ: {}", m.textures.join(", "));
    Ok(())
}

fn cmd_stage_demo(args: &[String]) -> Result<(), String> {
    let dir = PathBuf::from(opt(args, "--out").unwrap_or("stage-demo"));
    for p in fixtures::write_stage_demo(&dir).map_err(|e| e.to_string())? {
        info!("Generated: {}", p.display());
    }
    info!(
        "プレビュー: lucid-stage stage {}",
        dir.join("demo.toml").display()
    );
    Ok(())
}

fn load_score_and_motion(
    vmd: Option<&Path>,
    audio: Option<&Path>,
    lrc: Option<&Path>,
    auto_camera: bool,
    cache_dir: &Path,
    engine: &CameraEngine,
) -> Result<(StageScore, VmdCameraMotion), String> {
    let score = if let Some(audio_path) = audio {
        let (sc, _) =
            load_or_analyze_score(audio_path, lrc, cache_dir).map_err(|e| e.to_string())?;
        sc
    } else {
        let mut sc = StageScore::default_ambient(60.0);
        if let Some(lrc_path) = lrc {
            sc.lyrics = load_lrc_file(lrc_path, sc.duration).map_err(|e| e.to_string())?;
        }
        sc
    };

    let motion = if let Some(vmd_path) = vmd {
        let m =
            parse_vmd_camera_file(vmd_path, ParseOptions::default()).map_err(|e| e.to_string())?;
        log_vmd_summary(&m);
        m
    } else if auto_camera {
        let kfs = generate_auto_camera(&score, AutoCameraConfig::default(), engine);
        let bytes = encode_vmd_camera_bytes(&kfs);
        let mut m = parse_vmd_camera_bytes(&bytes, ParseOptions::default())
            .map_err(|e| e.to_string())?;
        m.source_name = Some(format!("auto-camera ({})", score.title));
        log_vmd_summary(&m);
        m
    } else {
        return Err("specify either --vmd <path> or --auto-camera".to_string());
    };

    Ok((score, motion))
}

fn compute_end_frame(score: &StageScore, motion: &VmdCameraMotion, fps: u32) -> u32 {
    let vmd_secs = f64::from(motion.last_frame().unwrap_or(0)) / 30.0;
    let secs = vmd_secs.max(if score.title == "Ambient Stage" {
        0.0
    } else {
        score.duration
    });
    (secs * f64::from(fps)).round() as u32
}

/// `--adjust idx:dx,dy,dz:dd:fov` を解析する（空欄フィールドは変更なし）。
fn parse_adjustment_spec(spec: &str) -> Result<KeyframeAdjustment, String> {
    let parts: Vec<&str> = spec.split(':').collect();
    if parts.len() != 4 {
        return Err(format!(
            "invalid --adjust '{spec}' (expected idx:dx,dy,dz:dd:fov, e.g. 2:0,1.5,0:-5:34)"
        ));
    }
    let index = parts[0]
        .parse::<usize>()
        .map_err(|_| format!("invalid keyframe index in --adjust '{spec}'"))?;
    let target_delta = if parts[1].is_empty() {
        None
    } else {
        let xyz: Vec<f32> = parts[1]
            .split(',')
            .map(|v| v.trim().parse::<f32>())
            .collect::<Result<_, _>>()
            .map_err(|_| format!("invalid dx,dy,dz in --adjust '{spec}'"))?;
        if xyz.len() != 3 {
            return Err(format!("expected 3 floats for dx,dy,dz in --adjust '{spec}'"));
        }
        Some([xyz[0], xyz[1], xyz[2]])
    };
    let distance_delta = if parts[2].is_empty() {
        None
    } else {
        Some(
            parts[2]
                .parse::<f32>()
                .map_err(|_| format!("invalid distance_delta in --adjust '{spec}'"))?,
        )
    };
    let view_angle = if parts[3].is_empty() {
        None
    } else {
        Some(
            parts[3]
                .parse::<u32>()
                .map_err(|_| format!("invalid view_angle in --adjust '{spec}'"))?,
        )
    };
    Ok(KeyframeAdjustment {
        index,
        target_delta,
        distance_delta,
        view_angle,
    })
}

fn require_arg<'a>(val: Option<&'a String>, flag: &str) -> Result<&'a str, String> {
    val.map(String::as_str)
        .ok_or_else(|| format!("missing value for {flag}"))
}

fn parse_u32(val: Option<&String>, flag: &str) -> Result<u32, String> {
    let s = require_arg(val, flag)?;
    s.parse::<u32>()
        .map_err(|_| format!("invalid unsigned integer for {flag}: '{s}'"))
}

fn parse_f32(val: Option<&String>, flag: &str) -> Result<f32, String> {
    let s = require_arg(val, flag)?;
    s.parse::<f32>()
        .map_err(|_| format!("invalid float for {flag}: '{s}'"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_test_a_to_e_fixtures_parse_and_evaluate_cleanly() {
        let engine = CameraEngine::default();
        let suites = [
            fixtures::test_a_fixed(),
            fixtures::test_b_dolly(),
            fixtures::test_c_pan_x(),
            fixtures::test_d_rotation(),
            fixtures::test_e_composite(),
        ];

        for kfs in suites {
            let bytes = encode_vmd_camera_bytes(&kfs);
            let motion = parse_vmd_camera_bytes(&bytes, ParseOptions::default()).unwrap();
            let last = motion.last_frame().unwrap();
            for frame in [0, last / 2, last] {
                let cam = engine.evaluate_frame(&motion, frame, 1920, 1080).unwrap();
                assert!(cam.view_proj.is_finite());
                assert!(cam.projection.is_finite());
            }
        }
    }

    #[test]
    fn parses_manual_adjustment_cli_spec() {
        let adj = parse_adjustment_spec("3:0.5,-1.0,2.0:-4.5:36").unwrap();
        assert_eq!(adj.index, 3);
        assert_eq!(adj.target_delta, Some([0.5, -1.0, 2.0]));
        assert_eq!(adj.distance_delta, Some(-4.5));
        assert_eq!(adj.view_angle, Some(36));

        let partial = parse_adjustment_spec("0:::40").unwrap();
        assert_eq!(partial.index, 0);
        assert_eq!(partial.target_delta, None);
        assert_eq!(partial.distance_delta, None);
        assert_eq!(partial.view_angle, Some(40));
    }
}
