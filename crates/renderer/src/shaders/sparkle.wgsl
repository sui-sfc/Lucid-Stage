// 曲の終わりにモデルから舞い上がる光の粒（加算合成のビルボード）。

struct SparkleUniform {
    view_proj: mat4x4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: SparkleUniform;

struct VOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_sparkle(
    @builtin(vertex_index) vi: u32,
    @location(0) pos_size: vec4<f32>,
    @location(1) color: vec4<f32>,
) -> VOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
    );
    let c = corners[vi];
    let world = pos_size.xyz + (u.right.xyz * c.x + u.up.xyz * c.y) * pos_size.w;
    var o: VOut;
    o.clip = u.view_proj * vec4<f32>(world, 1.0);
    o.local = c;
    o.color = color;
    return o;
}

@fragment
fn fs_sparkle(i: VOut) -> @location(0) vec4<f32> {
    let d = length(i.local);
    // 芯は白く、周りは色のにじみ
    let core = exp(-d * d * 18.0);
    let halo = exp(-d * d * 3.0) * 0.55;
    let a = (core + halo) * i.color.a;
    if (a < 0.003) {
        discard;
    }
    return vec4<f32>(mix(i.color.rgb, vec3<f32>(1.0), core), a);
}
