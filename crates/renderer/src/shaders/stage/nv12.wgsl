// 動画の書き出し: sRGB の画面を NV12 (BT.709・リミテッドレンジ) に変換する (Lucid と同じ)。
// 入力は sRGB の値をそのまま読む (Rgba8Unorm のビュー)。
struct Dims {
    w: u32,
    h: u32,
};

@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var<storage, read_write> out: array<u32>;
@group(0) @binding(2) var<uniform> dims: Dims;

const KR: f32 = 0.2126;
const KB: f32 = 0.0722;

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(KR, 1.0 - KR - KB, KB));
}

fn to_byte(v: f32) -> u32 {
    return u32(clamp(round(v), 0.0, 255.0));
}

fn chroma(c: vec3<f32>) -> u32 {
    let y = luma(c);
    let cb = 128.0 + 224.0 * (c.b - y) / (2.0 * (1.0 - KB));
    let cr = 128.0 + 224.0 * (c.r - y) / (2.0 * (1.0 - KR));
    return to_byte(cb) | (to_byte(cr) << 8u);
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let x0 = id.x * 4u;
    let y0 = id.y * 2u;
    if (x0 >= dims.w || y0 >= dims.h) {
        return;
    }
    let words_per_row = dims.w / 4u;
    var sum0 = vec3<f32>(0.0);
    var sum1 = vec3<f32>(0.0);
    for (var r = 0u; r < 2u; r++) {
        var word: u32 = 0u;
        for (var i = 0u; i < 4u; i++) {
            let c = textureLoad(src, vec2<u32>(x0 + i, y0 + r), 0).rgb;
            word |= to_byte(16.0 + 219.0 * luma(c)) << (8u * i);
            if (i < 2u) {
                sum0 += c;
            } else {
                sum1 += c;
            }
        }
        out[(y0 + r) * words_per_row + id.x] = word;
    }
    let uv = chroma(sum0 * 0.25) | (chroma(sum1 * 0.25) << 16u);
    out[dims.h * words_per_row + id.y * words_per_row + id.x] = uv;
}
