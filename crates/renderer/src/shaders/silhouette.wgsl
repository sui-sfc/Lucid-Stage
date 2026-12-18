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
};

@vertex
fn vs_sil(in: VertexIn) -> VertexOut {
    var out: VertexOut;
    out.clip_position = u_sil.view_proj * vec4<f32>(in.position, 1.0);
    out.world_pos = in.position;
    out.world_normal = in.normal;
    return out;
}

@fragment
fn fs_sil(in: VertexOut) -> @location(0) vec4<f32> {
    let n = normalize(in.world_normal);
    let view_dir = normalize(u_sil.camera_pos.xyz - in.world_pos);
    let rim = pow(1.0 - max(dot(n, view_dir), 0.0), 2.3);
    let key = max(dot(n, normalize(vec3<f32>(0.35, 0.85, 0.45))), 0.0);
    let core = vec3<f32>(0.045, 0.055, 0.080) * (0.65 + 0.35 * key);
    let rim_col = mix(u_sil.rim_color.rgb, vec3<f32>(1.0), 0.6) * rim * 0.92;
    return vec4<f32>(core + rim_col, 1.0);
}
