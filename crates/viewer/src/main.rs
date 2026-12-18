//! Lucid Stage: PMX モデル・モーション・カメラ・都市背景・歌詞を 1 本の MP4 にするソフト。
//!
//! サブコマンド（第二段階）:
//! - `stage <project.toml>`                 : プレビュー（音声付き）
//! - `export <project.toml> [...]`          : MP4 書き出し（歌詞オン/オフ/両方、背景のみ、PNG 連番）
//! - `gen-camera <project.toml> --out <vmd>`: 曲解析からカメラを自動生成して VMD で書き出す
//! - `new-project <path>`                   : プロジェクトの雛形を作る
//! - `inspect-pmx <file>`                   : PMX の中身を表示
//! - `generate-stage-demo --out <dir>`      : 合成素材のデモ一式（棒人形・ダンス・合成曲・LRC）
//!
//! サブコマンド（P0 検証用）:
//! - `view [vmd_path] [--frame N]`         : 3D 検証ビューワーを起動
//! - `render --vmd <path> --out <dir> ...`  : PNG 連番出力 (1920x1080, 30fps, sRGB)
//! - `inspect --vmd <path> --frame <N> ...` : カメラ状態・投影行列・基準点スクリーン座標の数値ダンプ
//! - `generate-fixtures --out <dir>`        : 仕様書 10.3 の Test A〜E 検証用 VMD を生成

mod audio;
mod diagnostics;
mod export;
mod fixtures;
mod gui;
mod stage;
mod stage_gui;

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
            // 引数 1 つが VMD パスであればそのままビューワーで開く（.toml ならプレビュー）
            let p = PathBuf::from(other);
            if p.extension().is_some_and(|e| e == "toml") && p.exists() {
                cmd_stage(&args[..1])
            } else if p.exists() {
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
Lucid Stage

Usage:
  lucid-stage stage <project.toml> [--start SEC]
  lucid-stage export <project.toml> [--out file.mp4] [--lyrics on|off|both] [--start SEC] [--end SEC]
                     [--width 1920 --height 1080 --fps 30] [--no-model] [--encoder auto|mf|ffmpeg] [--png-dir DIR]
  lucid-stage gen-camera <project.toml> --out camera.vmd
  lucid-stage new-project <project.toml>
  lucid-stage inspect-pmx <model.pmx>
  lucid-stage generate-stage-demo --out <dir>

P0 verification:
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
