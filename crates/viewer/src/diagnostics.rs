//! 仕様書 14 節・12.2 節（Level 3 数値比較）のログおよび診断ダンプ出力。

use camera_engine::{CoordinateConverter, EvaluatedCamera, project_world_to_screen};
use glam::Vec3;
use renderer::REFERENCE_POINTS_MMD;
use tracing::info;
use vmd_core::VmdCameraMotion;

/// 読み込んだ VMD のメタ情報をログに記録する。
pub fn log_vmd_summary(motion: &VmdCameraMotion) {
    info!(
        source = motion.source_name.as_deref().unwrap_or("<memory>"),
        header = %motion.header.format_id,
        bone_frames = motion.header.bone_frame_count,
        face_frames = motion.header.face_frame_count,
        camera_keyframes = motion.keyframes.len(),
        first_frame = ?motion.first_frame(),
        last_frame = ?motion.last_frame(),
        warnings = motion.warnings.len(),
        "VMD camera summary"
    );
    for w in &motion.warnings {
        tracing::warn!("VMD warning: {w}");
    }
}

/// 指定フレームの評価結果・Projection Matrix・基準点スクリーン座標をフォーマットして返す。
pub fn format_camera_report(cam: &EvaluatedCamera, width: u32, height: u32) -> String {
    let mut out = String::new();
    let m = cam.projection.to_cols_array_2d();

    out.push_str(&format!(
        "=== Frame {:.3} ({}x{}) ===\n",
        cam.raw_mmd.vmd_frame, width, height
    ));
    out.push_str(&format!(
        "[MMD Raw] target=({:.4}, {:.4}, {:.4}) rot_rad=({:.5}, {:.5}, {:.5}) dist={:.4} fov={:.3}deg perspective={}\n",
        cam.raw_mmd.target_position[0],
        cam.raw_mmd.target_position[1],
        cam.raw_mmd.target_position[2],
        cam.raw_mmd.rotation[0],
        cam.raw_mmd.rotation[1],
        cam.raw_mmd.rotation[2],
        cam.raw_mmd.distance,
        cam.raw_mmd.fov_deg,
        cam.raw_mmd.perspective,
    ));
    out.push_str(&format!(
        "[MMD Restored] eye=({:.4}, {:.4}, {:.4}) fwd=({:.4}, {:.4}, {:.4}) up=({:.4}, {:.4}, {:.4})\n",
        cam.restored_mmd.camera_position.x,
        cam.restored_mmd.camera_position.y,
        cam.restored_mmd.camera_position.z,
        cam.restored_mmd.forward.x,
        cam.restored_mmd.forward.y,
        cam.restored_mmd.forward.z,
        cam.restored_mmd.up.x,
        cam.restored_mmd.up.y,
        cam.restored_mmd.up.z,
    ));
    out.push_str(&format!(
        "[Lucid RH] target=({:.4}, {:.4}, {:.4}) eye=({:.4}, {:.4}, {:.4}) fwd=({:.4}, {:.4}, {:.4}) up=({:.4}, {:.4}, {:.4})\n",
        cam.state.target_position.x,
        cam.state.target_position.y,
        cam.state.target_position.z,
        cam.state.camera_position.x,
        cam.state.camera_position.y,
        cam.state.camera_position.z,
        cam.state.forward.x,
        cam.state.forward.y,
        cam.state.forward.z,
        cam.state.up.x,
        cam.state.up.y,
        cam.state.up.z,
    ));
    out.push_str(&format!(
        "[Projection Matrix (cols)]\n  c0={:?}\n  c1={:?}\n  c2={:?}\n  c3={:?}\n",
        m[0], m[1], m[2], m[3]
    ));
    out.push_str("[Reference Points Screen Projection]\n");
    for (name, mmd_pt) in REFERENCE_POINTS_MMD {
        let lucid_pt = CoordinateConverter::mmd_point_to_lucid(Vec3::from_array(mmd_pt));
        match project_world_to_screen(cam.view_proj, lucid_pt, width, height) {
            Some(sp) => out.push_str(&format!(
                "  {name:<18} -> screen=({:8.2}, {:8.2}) ndc_z={:.6}\n",
                sp.x, sp.y, sp.ndc_z
            )),
            None => out.push_str(&format!("  {name:<18} -> behind camera\n")),
        }
    }
    out
}
