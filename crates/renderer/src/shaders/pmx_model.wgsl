// PMX モデル: GPU スキニング + MMD 風トゥーン + 輪郭線 + 床への影。
// SCAN CITY の HDR 合成の後、深度テスト付きオーバーレイとして最終ターゲットへ直接描く
// （背景の明度上限・ブルームの影響を受けず、モデルが埋もれない）。
struct Globals {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    // 光が来る方向 (単位ベクトル)
    light_dir: vec4<f32>,
    // 縁の光の色 (テーマのアクセント色)
    accent_color: vec4<f32>,
    // x=モデルの明るさ y=縁の光 z=影の濃さ w=演出の強さ (0..1)
    model_params: vec4<f32>,
    // x,y=解像度 z=出力が sRGB なら 1 (表示空間の色をリニアへ戻す) w=これより下は消える高さ
    screen: vec4<f32>,
};

@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var<storage, read> bones: array<mat4x4<f32>>;

struct Material {
    diffuse: vec4<f32>,
    // rgb=環境色 a=スフィアの種類 (0 なし 1 乗算 2 加算)
    ambient: vec4<f32>,
    // rgb=反射色 a=反射の強さ
    specular: vec4<f32>,
    edge_color: vec4<f32>,
    // x=輪郭線の太さ y=テクスチャあり z=トゥーンあり
    misc: vec4<f32>,
};

@group(1) @binding(0) var<uniform> mat: Material;
@group(1) @binding(1) var tex: texture_2d<f32>;
@group(1) @binding(2) var sphere_tex: texture_2d<f32>;
@group(1) @binding(3) var toon_tex: texture_2d<f32>;
@group(1) @binding(4) var samp: sampler;
@group(1) @binding(5) var clamp_samp: sampler;

struct VIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) joints: vec4<u32>,
    @location(4) weights: vec4<f32>,
    @location(5) edge: f32,
};

struct VOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
};

// MMD 座標でスキニングし、z を反転して Lucid 右手系へ
fn skin(v: VIn) -> array<vec3<f32>, 2> {
    let m = bones[v.joints.x] * v.weights.x + bones[v.joints.y] * v.weights.y
          + bones[v.joints.z] * v.weights.z + bones[v.joints.w] * v.weights.w;
    let p = (m * vec4<f32>(v.pos, 1.0)).xyz;
    let n = (m * vec4<f32>(v.normal, 0.0)).xyz;
    return array<vec3<f32>, 2>(vec3<f32>(p.x, p.y, -p.z), normalize(vec3<f32>(n.x, n.y, -n.z)));
}

@vertex
fn vs_main(v: VIn) -> VOut {
    let s = skin(v);
    var o: VOut;
    o.world = s[0];
    o.normal = s[1];
    o.uv = v.uv;
    o.clip = g.view_proj * vec4<f32>(s[0], 1.0);
    return o;
}

// MMD と同じ表示空間（ガンマ）で計算した色を出力形式に合わせる
fn encode_out(c: vec4<f32>) -> vec4<f32> {
    if (g.screen.z > 0.5) {
        return vec4<f32>(pow(max(c.rgb, vec3<f32>(0.0)), vec3<f32>(2.2)), c.a);
    }
    return c;
}

fn shade(i: VOut) -> vec4<f32> {
    let n = normalize(i.normal);
    let l = g.light_dir.xyz;
    let view = normalize(g.camera_pos.xyz - i.world);
    // MMD の既定照明 (154/255) 相当
    let light = vec3<f32>(0.6);
    var color = clamp(mat.diffuse.rgb * light + mat.ambient.rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    var alpha = mat.diffuse.a;
    if (mat.misc.y > 0.5) {
        let t = textureSample(tex, samp, i.uv);
        color *= t.rgb;
        alpha *= t.a;
    }
    // スフィアマップ (視点空間の法線で引く。ここでは画面に対する法線の近似)
    let right = normalize(cross(vec3<f32>(0.0, 1.0, 0.0), view) + vec3<f32>(1e-5, 0.0, 0.0));
    let up = cross(view, right);
    let suv = vec2<f32>(dot(n, right), -dot(n, up)) * 0.5 + 0.5;
    let sp = textureSample(sphere_tex, samp, suv).rgb;
    if (mat.ambient.a > 1.5) {
        color += sp;
    } else if (mat.ambient.a > 0.5) {
        color *= sp;
    }
    // トゥーン: 光の当たり具合でランプを引く (上が明るい)
    let ndl = dot(n, l);
    let toon = textureSample(toon_tex, clamp_samp, vec2<f32>(0.5, clamp(0.5 - ndl * 0.5, 0.02, 0.98))).rgb;
    color *= toon;
    // 反射光
    let h = normalize(l + view);
    let spec = pow(max(dot(n, h), 0.0), max(mat.specular.a, 1.0)) * mat.specular.rgb * light;
    color += spec;
    // ステージ照明: 明るさ調整と、背景のネオンに馴染ませる縁の光
    color *= g.model_params.x;
    let rim = pow(1.0 - max(dot(n, view), 0.0), 3.0) * g.model_params.y;
    color += g.accent_color.rgb * rim * (0.6 + 0.4 * g.model_params.w);
    return vec4<f32>(color, alpha);
}

// 曲の終わり: 足元から光になって消える。消失ラインの近くは光る (0..1)
fn vanish_glow(world: vec3<f32>) -> f32 {
    let cell = floor(world * 1.5);
    let n = fract(sin(dot(cell, vec3<f32>(12.9898, 78.233, 37.719))) * 43758.5453);
    let d = world.y - (g.screen.w + n * 1.6);
    if (d < 0.0) {
        discard;
    }
    return 1.0 - smoothstep(0.0, 1.4, d);
}

@fragment
fn fs_main(i: VOut) -> @location(0) vec4<f32> {
    let glow = vanish_glow(i.world);
    var c = shade(i);
    if (c.a < 0.004) {
        discard;
    }
    c = vec4<f32>(c.rgb + (g.accent_color.rgb * 1.2 + vec3<f32>(0.6)) * glow, max(c.a, glow));
    return encode_out(c);
}

// 輪郭線: 法線方向へ画面上で一定の太さだけ押し出し、裏面だけ描く
@vertex
fn vs_edge(v: VIn) -> VOut {
    let s = skin(v);
    var o: VOut;
    let clip = g.view_proj * vec4<f32>(s[0], 1.0);
    let cn = (g.view_proj * vec4<f32>(s[1], 0.0)).xy;
    let px = mat.misc.x * v.edge * g.screen.y / 1080.0 * 1.2;
    var off = vec2<f32>(0.0);
    if (dot(cn, cn) > 1e-10) {
        off = normalize(cn) * px * 2.0 / g.screen.xy * clip.w;
    }
    o.clip = vec4<f32>(clip.xy + off, clip.z, clip.w);
    o.world = s[0];
    o.normal = s[1];
    o.uv = v.uv;
    return o;
}

@fragment
fn fs_edge(i: VOut) -> @location(0) vec4<f32> {
    let glow = vanish_glow(i.world);
    var a = mat.edge_color.a * mat.diffuse.a;
    if (mat.misc.y > 0.5) {
        a *= textureSample(tex, samp, i.uv).a;
    }
    if (a < 0.1) {
        discard;
    }
    return encode_out(vec4<f32>(mat.edge_color.rgb * g.model_params.x + g.accent_color.rgb * glow, a));
}

// 床への影: 光の方向へ y=0 に押しつぶす (ステンシルで重なりを 1 回だけ塗る)
@vertex
fn vs_shadow(v: VIn) -> VOut {
    let s = skin(v);
    let l = g.light_dir.xyz;
    let p = s[0] - l * (s[0].y / max(l.y, 0.2));
    var o: VOut;
    o.world = vec3<f32>(p.x, 0.02, p.z);
    o.normal = vec3<f32>(0.0, 1.0, 0.0);
    o.uv = v.uv;
    o.clip = g.view_proj * vec4<f32>(o.world, 1.0);
    return o;
}

@fragment
fn fs_shadow(i: VOut) -> @location(0) vec4<f32> {
    // 足元から遠い影ほど薄く
    let d = length(i.world.xz) * 0.03;
    return vec4<f32>(0.0, 0.0, 0.0, g.model_params.z * exp(-d * d * 0.5));
}
