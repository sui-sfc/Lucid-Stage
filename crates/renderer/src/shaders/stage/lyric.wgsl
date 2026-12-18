// 歌詞: ビルの側面に貼る文字の板 (白固定)。
@group(1) @binding(0) var glyphs: texture_2d<f32>;
@group(1) @binding(1) var glyph_samp: sampler;

struct LIn {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    // x=不透明度 y=光彩
    @location(2) style: vec2<f32>,
};

struct LOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) style: vec2<f32>,
};

@vertex
fn vs_lyric(v: LIn) -> LOut {
    var o: LOut;
    o.clip = g.view_proj * vec4<f32>(v.pos, 1.0);
    o.uv = v.uv;
    o.style = v.style;
    return o;
}

@fragment
fn fs_lyric(i: LOut) -> @location(0) vec4<f32> {
    let a = textureSample(glyphs, glyph_samp, i.uv).r;
    // 文字の周りにうっすら光る縁 (ミップを使わず近傍を 4 点見る)
    let d = vec2<f32>(dpdx(i.uv.x), dpdy(i.uv.y)) * 3.0;
    let halo = (textureSample(glyphs, glyph_samp, i.uv + vec2(d.x, 0.0)).r + textureSample(glyphs, glyph_samp, i.uv - vec2(d.x, 0.0)).r
              + textureSample(glyphs, glyph_samp, i.uv + vec2(0.0, d.y)).r + textureSample(glyphs, glyph_samp, i.uv - vec2(0.0, d.y)).r) * 0.25;
    let white = vec3<f32>(1.0) * (1.0 + i.style.y);
    let alpha = clamp(a + halo * 0.35, 0.0, 1.0) * i.style.x;
    return vec4<f32>(white * alpha, alpha);
}
