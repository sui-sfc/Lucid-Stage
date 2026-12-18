// ポストプロセス合成: HDR シーン + 2 段階ピラミッドブルーム (1/2 + 1/4) +
// 水平アナモルフィックフレア + 外周色収差（中央セーフゾーン保護）+ ACES トーンマップ +
// 微細フィルムグレイン + 背景明度上限 (max_luma)。

struct StagePostUniform {
    // x = width, y = height, z = max_luma, w = time
    params: vec4<f32>,
    // x = intensity, y = beat_pulse, z = is_final_chorus, w = bloom_strength
    fx: vec4<f32>,
};

@group(0) @binding(0) var scene_tex: texture_2d<f32>;
@group(0) @binding(1) var bloom_tight: texture_2d<f32>;
@group(0) @binding(2) var bloom_wide: texture_2d<f32>;
@group(0) @binding(3) var tex_samp: sampler;
@group(0) @binding(4) var<uniform> u: StagePostUniform;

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

fn hash2(p: vec2<f32>) -> f32 {
    let q = fract(p * vec2<f32>(123.34, 456.21));
    let r = q + dot(q, q + 45.32);
    return fract(r.x * r.y);
}

fn tonemap_aces(x: vec3<f32>) -> vec3<f32> {
    return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn luma_709(rgb: vec3<f32>) -> f32 {
    return dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// 背景明度上限 (max_luma) を滑らかに適用し、前景モデルが背景に埋もれないようにする
fn apply_max_luma(rgb: vec3<f32>, max_luma: f32) -> vec3<f32> {
    let srgb_est = pow(max(rgb, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2));
    let lum = luma_709(srgb_est);
    if (lum <= max_luma || lum <= 1e-5) {
        return rgb;
    }
    let excess = lum - max_luma;
    let compressed = max_luma + excess * 0.15;
    let ratio = compressed / lum;
    return rgb * pow(ratio, 2.2);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let uv = in.uv;
    let res = max(u.params.xy, vec2<f32>(1.0, 1.0));
    let intensity = u.fx.x;
    let beat = u.fx.y;
    let is_final = u.fx.z;
    let bloom_strength = u.fx.w;

    // 外周のみに控えめな色収差（中央セーフゾーン内はゼロにしてモデル周辺を滲ませない）
    let from_c = uv - vec2<f32>(0.5, 0.5);
    let dist_c = length(from_c);
    let safe_r = length(vec2<f32>((uv.x - 0.5) / 0.24, (uv.y - 0.62) / 0.36));
    let edge_mask = smoothstep(0.95, 1.65, safe_r);
    let ca_mag = (0.00035 + 0.0012 * dist_c * dist_c + 0.0012 * beat * intensity) * edge_mask;
    let ca = ca_mag * (from_c / max(dist_c, 0.001));

    let r_ch = textureSample(scene_tex, tex_samp, clamp(uv + ca, vec2<f32>(0.0), vec2<f32>(1.0))).r;
    let g_ch = textureSample(scene_tex, tex_samp, uv).g;
    let b_ch = textureSample(scene_tex, tex_samp, clamp(uv - ca, vec2<f32>(0.0), vec2<f32>(1.0))).b;
    var col = vec3<f32>(r_ch, g_ch, b_ch);

    // 2 段階 HDR ブルーム + 水平アナモルフィックフレア
    let b_tight = textureSample(bloom_tight, tex_samp, uv).rgb;
    let b_wide = textureSample(bloom_wide, tex_samp, uv).rgb;
    let flare_l = textureSample(bloom_wide, tex_samp, clamp(uv - vec2<f32>(0.022, 0.0), vec2<f32>(0.0), vec2<f32>(1.0))).rgb;
    let flare_r = textureSample(bloom_wide, tex_samp, clamp(uv + vec2<f32>(0.022, 0.0), vec2<f32>(0.0), vec2<f32>(1.0))).rgb;
    let anamorphic = (flare_l + flare_r) * 0.24;
    let bloom_total = b_tight * 0.72 + b_wide * 0.62 + anamorphic * (0.30 + 0.45 * intensity);
    col = col + bloom_total * bloom_strength * (0.85 + 0.25 * beat + 0.25 * is_final);

    // 控えめなビネット（画面外縁の走査光を暗く潰さない範囲で留める）
    let aspect = res.x / res.y;
    let p_aspect = from_c * vec2<f32>(aspect, 1.0) * 2.0;
    let vig = smoothstep(2.75, 1.05, length(p_aspect));
    col = col * mix(0.84, 1.0, vig);

    // ACES フィルミックトーンマップ + 微細フィルムグレイン
    col = tonemap_aces(col * 1.12);
    let gl = dot(col, vec3<f32>(0.333));
    let grain = (hash2(uv * res + fract(u.params.w * 7.0) * 97.0) - 0.5) * (0.0055 * (1.0 - gl));
    col = max(col + vec3<f32>(grain), vec3<f32>(0.0));

    // 背景の最大輝度上限 (max_luma)
    col = apply_max_luma(col, u.params.z);
    return vec4<f32>(col, 1.0);
}
