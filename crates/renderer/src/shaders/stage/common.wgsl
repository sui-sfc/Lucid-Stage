// Stage 共通: フレームごとの定数。ワールド座標は Lucid 右手系 (MMD の z を反転したもの)。
struct Globals {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    // 光が来る方向 (単位ベクトル)
    light_dir: vec4<f32>,
    // テーマの基調色 / アクセント色 (リニア RGB)
    base_color: vec4<f32>,
    accent_color: vec4<f32>,
    // x=時刻(秒) y=演出の出力 (0..1) z=拍のパルス (0..1) w=背景の明度上限
    params: vec4<f32>,
    // x=モデルの明るさ y=リム光 z=影の濃さ w=床の反射
    model_params: vec4<f32>,
    // 中央セーフゾーン (画素: x0, y0, x1, y1)。背景の強い光をここで弱める
    safe_rect: vec4<f32>,
    // x,y=解像度 z=霧の濃さ w=スキャンラインの位置 (0..1)
    screen: vec4<f32>,
};

@group(0) @binding(0) var<uniform> g: Globals;

fn hash21(p: vec2<f32>) -> f32 {
    var q = fract(p * vec2<f32>(123.34, 456.21));
    q += dot(q, q + 45.32);
    return fract(q.x * q.y);
}

fn luminance(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// 背景の光を明度上限とセーフゾーンで抑える (モデルが埋もれないように)
fn tame_background(c: vec3<f32>, frag: vec2<f32>) -> vec3<f32> {
    let r = g.safe_rect;
    let soft = 0.08 * g.screen.y;
    let inside_x = smoothstep(r.x - soft, r.x + soft, frag.x) * (1.0 - smoothstep(r.z - soft, r.z + soft, frag.x));
    let inside_y = smoothstep(r.y - soft, r.y + soft, frag.y) * (1.0 - smoothstep(r.w - soft, r.w + soft, frag.y));
    let inside = inside_x * inside_y * step(r.x, r.z);
    var out = c * (1.0 - 0.6 * inside);
    let lum = luminance(out);
    let cap = g.params.w;
    if (lum > cap) {
        out *= cap / lum;
    }
    return out;
}

fn apply_fog(c: vec3<f32>, world: vec3<f32>) -> vec3<f32> {
    let d = distance(world, g.camera_pos.xyz);
    let f = 1.0 - exp(-d * g.screen.z);
    let fog = g.base_color.rgb * 0.06 + vec3<f32>(0.004, 0.005, 0.01);
    return mix(c, fog, clamp(f, 0.0, 1.0));
}
