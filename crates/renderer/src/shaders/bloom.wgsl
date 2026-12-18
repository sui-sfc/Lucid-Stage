// ブルーム (2 パス: 高輝度抽出 + 分離ガウシアンぼかし、Lucid 継承)。

struct BloomParams {
    // xy: ぼかし/サンプル方向 (1/w, 0) または (0, 1/h), z: 閾値, w: ニー幅
    dir_thresh: vec4<f32>,
};

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var src_samp: sampler;
@group(0) @binding(2) var<uniform> params: BloomParams;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> VsOut {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var o: VsOut;
    o.pos = vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
    o.uv = vec2<f32>(p.x, 1.0 - p.y);
    return o;
}

@fragment
fn fs_bright(in: VsOut) -> @location(0) vec4<f32> {
    let texel = params.dir_thresh.xy;
    let c0 = textureSample(src_tex, src_samp, in.uv + vec2<f32>(-texel.x, -texel.y)).rgb;
    let c1 = textureSample(src_tex, src_samp, in.uv + vec2<f32>( texel.x, -texel.y)).rgb;
    let c2 = textureSample(src_tex, src_samp, in.uv + vec2<f32>(-texel.x,  texel.y)).rgb;
    let c3 = textureSample(src_tex, src_samp, in.uv + vec2<f32>( texel.x,  texel.y)).rgb;
    let c = (c0 + c1 + c2 + c3) * 0.25;

    let lum = max(c.r, max(c.g, c.b));
    let thresh = params.dir_thresh.z;
    let knee = max(params.dir_thresh.w, 1e-4);
    let soft = clamp(lum - thresh + knee, 0.0, 2.0 * knee);
    let contrib = max(lum - thresh, soft * soft / (4.0 * knee)) / max(lum, 1e-5);
    return vec4<f32>(c * contrib, 1.0);
}

@fragment
fn fs_blur(in: VsOut) -> @location(0) vec4<f32> {
    let step_uv = params.dir_thresh.xy;
    var acc = textureSample(src_tex, src_samp, in.uv).rgb * 0.227027;
    acc = acc + (textureSample(src_tex, src_samp, in.uv + step_uv * 1.384615).rgb
               + textureSample(src_tex, src_samp, in.uv - step_uv * 1.384615).rgb) * 0.316216;
    acc = acc + (textureSample(src_tex, src_samp, in.uv + step_uv * 3.230769).rgb
               + textureSample(src_tex, src_samp, in.uv - step_uv * 3.230769).rgb) * 0.070270;
    return vec4<f32>(acc, 1.0);
}
