// 人型シルエットプレビュー専用シェーダー（ポストプロセス後のオーバーレイパスで描画）。
// 背景明度上限 (max_luma) やブルームの影響を受けず、前景モデルの視認性・干渉を正確に確認できる。

struct SilhouetteUniform {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    rim_color: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u_sil: SilhouetteUniform;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv_meta: vec4<f32>,
};

struct VertexOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) kind: f32,
};

@vertex
fn vs_sil(in: VertexIn) -> VertexOut {
    var out: VertexOut;
    out.clip_position = u_sil.view_proj * vec4<f32>(in.position, 1.0);
    out.world_pos = in.position;
    out.world_normal = in.normal;
    out.kind = in.uv_meta.z;
    return out;
}

@fragment
fn fs_sil(in: VertexOut) -> @location(0) vec4<f32> {
    let n = normalize(in.world_normal);
    if (in.kind > 3.5) {
        // 高台: 暗い地面に走査光の色の格子、縁は光るリング、崖は下へ向かって消える縦線
        let radius = max(u_sil.rim_color.w, 1.0);
        let acc = u_sil.rim_color.rgb;
        let base = vec3<f32>(0.006, 0.007, 0.011);
        if (n.y > 0.5) {
            let r = length(in.world_pos.xz) / radius;
            let g = in.world_pos.xz / 6.0;
            let d = abs(fract(g - 0.5) - 0.5) / max(fwidth(g), vec2<f32>(1e-4));
            let grid = 1.0 - min(min(d.x, d.y), 1.0);
            let ring = smoothstep(0.97, 0.995, r) + 0.35 * smoothstep(0.80, 0.82, r) * (1.0 - smoothstep(0.82, 0.84, r));
            return vec4<f32>(base + acc * (grid * 0.10 * (1.0 - 0.5 * r) + ring * 0.9), 1.0);
        }
        let depth = clamp(-in.world_pos.y / 60.0, 0.0, 1.0);
        let a = atan2(in.world_pos.z, in.world_pos.x) * 24.0;
        let da = abs(fract(a) - 0.5) / max(fwidth(a), 1e-4);
        let lines = (1.0 - min(da, 1.0)) * (1.0 - depth);
        let lip = 1.0 - smoothstep(0.0, 0.06, depth);
        return vec4<f32>(base + acc * (lines * 0.25 + lip * 0.6), 1.0);
    }
    let view_dir = normalize(u_sil.camera_pos.xyz - in.world_pos);
    let rim = pow(1.0 - max(dot(n, view_dir), 0.0), 2.3);
    let key = max(dot(n, normalize(vec3<f32>(0.35, 0.85, 0.45))), 0.0);
    let core = vec3<f32>(0.045, 0.055, 0.080) * (0.65 + 0.35 * key);
    let rim_col = mix(u_sil.rim_color.rgb, vec3<f32>(1.0), 0.6) * rim * 0.92;
    return vec4<f32>(core + rim_col, 1.0);
}
