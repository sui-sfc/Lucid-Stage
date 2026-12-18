// PMX モデル: GPU スキニング + MMD 風トゥーン + 輪郭線 + 床への影 + 床の反射。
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

// 床 (y=0) に映った鏡像
@vertex
fn vs_mirror(v: VIn) -> VOut {
    let s = skin(v);
    var o: VOut;
    o.world = vec3<f32>(s[0].x, -s[0].y, s[0].z);
    o.normal = vec3<f32>(s[1].x, -s[1].y, s[1].z);
    o.uv = v.uv;
    o.clip = g.view_proj * vec4<f32>(o.world, 1.0);
    return o;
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
    color += g.accent_color.rgb * rim * (0.6 + 0.4 * g.params.y);
    return vec4<f32>(color, alpha);
}

@fragment
fn fs_main(i: VOut) -> @location(0) vec4<f32> {
    let c = shade(i);
    if (c.a < 0.004) {
        discard;
    }
    return c;
}

@fragment
fn fs_mirror(i: VOut) -> @location(0) vec4<f32> {
    let c = shade(i);
    if (c.a < 0.004) {
        discard;
    }
    // 床から離れるほど薄く
    let fade = exp(i.world.y * 0.08);
    return vec4<f32>(c.rgb * g.model_params.w * fade, c.a);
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
    var a = mat.edge_color.a * mat.diffuse.a;
    if (mat.misc.y > 0.5) {
        a *= textureSample(tex, samp, i.uv).a;
    }
    if (a < 0.1) {
        discard;
    }
    return vec4<f32>(mat.edge_color.rgb * g.model_params.x, a);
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
