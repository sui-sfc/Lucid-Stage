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
        // 街の明かりが落ちると (acc → 0) 円盤も闇に溶ける
        let base = vec3<f32>(0.006, 0.007, 0.011) * min(1.0, max(acc.r, max(acc.g, acc.b)) * 3.0);
        if (n.y > 0.5) {
            let r = length(in.world_pos.xz) / radius;
            let g = in.world_pos.xz / 6.0;
            let d = abs(fract(g - 0.5) - 0.5) / max(fwidth(g), vec2<f32>(1e-4));
            let grid = 1.0 - min(min(d.x, d.y), 1.0);
            let ring = smoothstep(0.97, 0.995, r) + 0.35 * smoothstep(0.80, 0.82, r) * (1.0 - smoothstep(0.82, 0.84, r));
            return vec4<f32>(base + acc * (grid * 0.10 * (1.0 - 0.5 * r) + ring * 0.9), 1.0);
        }
        if (n.y < -0.5) {
            // 底面: 浮遊盤の下から漏れる光の輪
            let r = length(in.world_pos.xz) / radius;
            let rings = 0.5 + 0.5 * cos(r * 40.0);
            let glow = (1.0 - r) * 0.25 + rings * 0.08 * (1.0 - r) + smoothstep(0.9, 1.0, r) * 0.5;
            return vec4<f32>(base + acc * glow, 1.0);
        }
        // 縁: 光る帯
        let t = clamp(-in.world_pos.y / 2.5, 0.0, 1.0);
        return vec4<f32>(base + acc * (0.55 + 0.35 * (1.0 - t)), 1.0);
    }
    let view_dir = normalize(u_sil.camera_pos.xyz - in.world_pos);
    let rim = pow(1.0 - max(dot(n, view_dir), 0.0), 2.3);
    let key = max(dot(n, normalize(vec3<f32>(0.35, 0.85, 0.45))), 0.0);
    let core = vec3<f32>(0.045, 0.055, 0.080) * (0.65 + 0.35 * key);
    let rim_col = mix(u_sil.rim_color.rgb, vec3<f32>(1.0), 0.6) * rim * 0.92;
    return vec4<f32>(core + rim_col, 1.0);
}
