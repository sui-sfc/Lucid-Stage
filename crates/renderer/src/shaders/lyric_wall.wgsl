// ビル側面 3D 歌詞パネルシェーダー
//
// - 歌詞の色は白で固定（仕様書 2 節）
// - 確からしさが低い行は不透明度・サイズを抑えて違和感を逃がす（仕様書 4 節）

struct LyricUniform {
    view_proj: mat4x4<f32>,
    // x = alpha, y = confidence, z = progress, w = reserved
    params: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u_lyric: LyricUniform;
@group(0) @binding(1)
var lyric_tex: texture_2d<f32>;
@group(0) @binding(2)
var lyric_smp: sampler;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
};

struct VertexOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_lyric(in: VertexIn) -> VertexOut {
    var out: VertexOut;
    out.clip_position = u_lyric.view_proj * vec4<f32>(in.position, 1.0);
    out.uv = in.uv;
    return out;
}

@fragment
fn fs_lyric(in: VertexOut) -> @location(0) vec4<f32> {
    let sample = textureSample(lyric_tex, lyric_smp, in.uv);
    // 左端・右端のソフトフェード枠 + 暗い建築プレートで可読性を確保
    let edge_x = smoothstep(0.0, 0.04, in.uv.x) * smoothstep(1.0, 0.96, in.uv.x);
    let edge_y = smoothstep(0.0, 0.08, in.uv.y) * smoothstep(1.0, 0.92, in.uv.y);
    let frame_mask = edge_x * edge_y;

    let backdrop_alpha = 0.38 * frame_mask * u_lyric.params.x;
    let glyph_alpha = sample.a * u_lyric.params.x;

    // 歌詞は白固定。背景プレートは暗色で文字を引き立てる
    let out_alpha = clamp(backdrop_alpha + glyph_alpha * (1.0 - backdrop_alpha), 0.0, 1.0);
    let text_mix = select(0.0, glyph_alpha / max(out_alpha, 1e-4), out_alpha > 1e-4);
    let rgb = mix(vec3<f32>(0.015, 0.022, 0.032), vec3<f32>(1.0, 1.0, 1.0), clamp(text_mix * 1.15, 0.0, 1.0));
    return vec4<f32>(rgb, out_alpha);
}
