// 仕上げ: 明るい部分を縮小してぼかし (ブルーム)、元の絵に足して出力形式 (sRGB) へ。
struct Post {
    // x=ブルームの強さ y=しきい値 z,w=1 画素の大きさ (ぼかし用)
    p: vec4<f32>,
    dir: vec4<f32>,
};

@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var bloom_tex: texture_2d<f32>;
@group(0) @binding(2) var lin: sampler;
@group(0) @binding(3) var<uniform> post: Post;

struct FOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_full(@builtin(vertex_index) i: u32) -> FOut {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var o: FOut;
    o.clip = vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
    o.uv = vec2<f32>(p.x, 1.0 - p.y);
    return o;
}

@fragment
fn fs_bright(i: FOut) -> @location(0) vec4<f32> {
    // 4x4 の平均 (線形補間で 4 点)
    let o = post.p.zw;
    var c = textureSample(src, lin, i.uv + vec2(-o.x, -o.y)).rgb + textureSample(src, lin, i.uv + vec2(o.x, -o.y)).rgb
          + textureSample(src, lin, i.uv + vec2(-o.x, o.y)).rgb + textureSample(src, lin, i.uv + vec2(o.x, o.y)).rgb;
    c *= 0.25;
    let l = max(max(c.r, c.g), c.b);
    let k = max(l - post.p.y, 0.0) / max(l, 1e-4);
    return vec4<f32>(c * k, 1.0);
}

@fragment
fn fs_blur(i: FOut) -> @location(0) vec4<f32> {
    let w = array<f32, 5>(0.227027, 0.1945946, 0.1216216, 0.054054, 0.016216);
    var c = textureSample(src, lin, i.uv).rgb * w[0];
    for (var k = 1; k < 5; k++) {
        let off = post.dir.xy * f32(k) * 1.5;
        c += (textureSample(src, lin, i.uv + off).rgb + textureSample(src, lin, i.uv - off).rgb) * w[k];
    }
    return vec4<f32>(c, 1.0);
}

@fragment
fn fs_composite(i: FOut) -> @location(0) vec4<f32> {
    let base = textureSample(src, lin, i.uv).rgb;
    let b = textureSample(bloom_tex, lin, i.uv).rgb;
    var c = base + b * post.p.x;
    // 1 を超えた分だけゆるく圧縮 (モデルの色はほぼそのまま)
    let m = max(max(c.r, c.g), c.b);
    if (m > 0.8) {
        c *= (0.8 + (1.0 - exp(-(m - 0.8) * 2.5)) * 0.2) / m;
    }
    return vec4<f32>(encode_out(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0))), 1.0);
}
