//! Lucid-Stage: MMD Camera VMD Import & Rendering Compatibility (P0 Verification Tool)
//!
//! サブコマンド:
//! - `view [vmd_path] [--frame N]`         : 3D 検証ビューワーを起動
//! - `render --vmd <path> --out <dir> ...`  : PNG 連番出力 (1920x1080, 30fps, sRGB)
//! - `inspect --vmd <path> --frame <N> ...` : カメラ状態・投影行列・基準点スクリーン座標の数値ダンプ
//! - `generate-fixtures --out <dir>`        : 仕様書 10.3 の Test A〜E 検証用 VMD を生成

mod diagnostics;
mod fixtures;
mod gui;

use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

use camera_engine::CameraEngine;
use renderer::{OffscreenPngRenderer, frame_png_path};
use tracing::{error, info};
use vmd_core::{ParseOptions, parse_vmd_camera_file};

use crate::diagnostics::{format_camera_report, log_vmd_summary};

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        return match gui::run_viewer(None, 0) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                error!("{e}");
                ExitCode::FAILURE
            }
        };
    }

    let result = match args[0].as_str() {
        "view" => cmd_view(&args[1..]),
        "render" => cmd_render(&args[1..]),
        "inspect" => cmd_inspect(&args[1..]),
        "generate-fixtures" => cmd_generate_fixtures(&args[1..]),
        "-h" | "--help" | "help" => {
            print_usage();
            Ok(())
        }
        other => {
            // 引数 1 つが VMD パスであればそのままビューワーで開く
            let p = PathBuf::from(other);
            if p.exists() {
                gui::run_viewer(Some(p), 0)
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
Lucid-Stage (P0 MMD Camera VMD Verification)

Usage:
  lucid-stage [view] [vmd_path] [--frame N]
  lucid-stage render --vmd <path> --out <dir> [--start N] [--end M] [--width 1920] [--height 1080]
  lucid-stage inspect --vmd <path> [--frame N] [--width 1920] [--height 1080]
  lucid-stage generate-fixtures --out <dir>
"
    );
}

fn cmd_view(args: &[String]) -> Result<(), String> {
    let mut vmd = None;
    let mut frame = 0u32;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--frame" => {
                i += 1;
                frame = parse_u32(args.get(i), "--frame")?;
            }
            "--vmd" => {
                i += 1;
                vmd = Some(PathBuf::from(require_arg(args.get(i), "--vmd")?));
            }
            s if !s.starts_with('-') && vmd.is_none() => {
                vmd = Some(PathBuf::from(s));
            }
            other => return Err(format!("unknown option for view: {other}")),
        }
        i += 1;
    }
    gui::run_viewer(vmd, frame)
}

fn cmd_render(args: &[String]) -> Result<(), String> {
    let mut vmd: Option<PathBuf> = None;
    let mut out_dir: Option<PathBuf> = None;
    let mut start: Option<u32> = None;
    let mut end: Option<u32> = None;
    let mut width: u32 = 1920;
    let mut height: u32 = 1080;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--vmd" => {
                i += 1;
                vmd = Some(PathBuf::from(require_arg(args.get(i), "--vmd")?));
            }
            "--out" => {
                i += 1;
                out_dir = Some(PathBuf::from(require_arg(args.get(i), "--out")?));
            }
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
            other => return Err(format!("unknown option for render: {other}")),
        }
        i += 1;
    }

    let vmd_path = vmd.ok_or_else(|| "missing required --vmd <path>".to_string())?;
    let out_dir = out_dir.ok_or_else(|| "missing required --out <dir>".to_string())?;

    let motion =
        parse_vmd_camera_file(&vmd_path, ParseOptions::default()).map_err(|e| e.to_string())?;
    log_vmd_summary(&motion);

    let start_frame = start.unwrap_or_else(|| motion.first_frame().unwrap_or(0));
    let end_frame = end.unwrap_or_else(|| motion.last_frame().unwrap_or(start_frame));
    if end_frame < start_frame {
        return Err(format!(
            "--end ({end_frame}) must be >= --start ({start_frame})"
        ));
    }

    let engine = CameraEngine::default();
    let renderer = pollster::block_on(OffscreenPngRenderer::new_headless(width, height))
        .map_err(|e| e.to_string())?;

    info!(
        start_frame,
        end_frame,
        width,
        height,
        out_dir = %out_dir.display(),
        backend = ?renderer.adapter_info().backend,
        "Starting PNG sequence render"
    );

    for frame in start_frame..=end_frame {
        let cam = engine
            .evaluate_frame(&motion, frame, width, height)
            .ok_or_else(|| format!("no camera state available at frame {frame}"))?;
        let path = frame_png_path(&out_dir, u64::from(frame));
        renderer
            .render_to_png(&cam, &path)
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

fn require_arg<'a>(val: Option<&'a String>, flag: &str) -> Result<&'a str, String> {
    val.map(String::as_str)
        .ok_or_else(|| format!("missing value for {flag}"))
}

fn parse_u32(val: Option<&String>, flag: &str) -> Result<u32, String> {
    let s = require_arg(val, flag)?;
    s.parse::<u32>()
        .map_err(|_| format!("invalid unsigned integer for {flag}: '{s}'"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vmd_core::{encode_vmd_camera_bytes, parse_vmd_camera_bytes};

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
}
