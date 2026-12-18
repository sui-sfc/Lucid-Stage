// 都市背景: 空・床 (グリッド + ステージの輪) ・ビル群 (窓・ネオンの縁・スキャンライン)。

struct SkyOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) ndc: vec2<f32>,
};

@vertex
fn vs_sky(@builtin(vertex_index) i: u32) -> SkyOut {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u)) * 2.0 - 1.0;
    var o: SkyOut;
    o.clip = vec4<f32>(p, 0.0, 1.0);
    o.ndc = p;
    return o;
}

@fragment
fn fs_sky(i: SkyOut) -> @location(0) vec4<f32> {
    let far = g.inv_view_proj * vec4<f32>(i.ndc, 1.0, 1.0);
    let dir = normalize(far.xyz / far.w - g.camera_pos.xyz);
    let up = clamp(dir.y, -1.0, 1.0);
    let horizon = exp(-abs(up) * 7.0);
    var c = g.base_color.rgb * (0.015 + 0.08 * horizon) + g.accent_color.rgb * 0.035 * horizon * (0.5 + g.params.y);
    c += vec3<f32>(0.002, 0.003, 0.008);
    return vec4<f32>(tame_background(c, i.clip.xy), 1.0);
}

// --- 床 ---
struct GroundOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
};

@vertex
fn vs_ground(@builtin(vertex_index) i: u32) -> GroundOut {
    let c = array<vec2<f32>, 6>(vec2(-1.0, -1.0), vec2(1.0, -1.0), vec2(1.0, 1.0), vec2(-1.0, -1.0), vec2(1.0, 1.0), vec2(-1.0, 1.0));
    let w = vec3<f32>(c[i].x * 9000.0, 0.0, c[i].y * 9000.0);
    var o: GroundOut;
    o.world = w;
    o.clip = g.view_proj * vec4<f32>(w, 1.0);
    return o;
}

fn grid_line(coord: vec2<f32>, spacing: f32, width: f32) -> f32 {
    let q = coord / spacing;
    let d = abs(fract(q - 0.5) - 0.5) / fwidth(q);
    return 1.0 - clamp(min(d.x, d.y) - width, 0.0, 1.0);
}

@fragment
fn fs_ground(i: GroundOut) -> @location(0) vec4<f32> {
    let p = i.world.xz;
    let r = length(p);
    let power = g.params.y;
    let beat = g.params.z;
    // 通りに沿った大きなグリッドと、ステージ周りの細かいグリッド
    let big = grid_line(p, 160.0, 0.4) * (0.35 + 0.5 * power);
    let fine = grid_line(p, 20.0, 0.2) * exp(-r * 0.012) * 0.6;
    // ステージの輪 (拍で脈打つ)
    let ring_r = 34.0;
    let ring = exp(-pow((r - ring_r) * 0.45, 2.0)) * (0.5 + 0.8 * beat) + exp(-pow((r - ring_r * 1.6) * 0.3, 2.0)) * 0.25 * power;
    var c = g.base_color.rgb * (big + fine) * 0.5 + g.accent_color.rgb * ring * 0.9;
    // 走査線: 中心から外へ広がる波
    let wave = exp(-pow((r - g.screen.w * 2400.0) * 0.02, 2.0)) * 0.35 * power;
    c += g.base_color.rgb * wave;
    c = apply_fog(c, i.world);
    c = tame_background(c, i.clip.xy);
    // 近くは少し透かして鏡像 (床の反射) を見せる
    let alpha = mix(0.72, 1.0, smoothstep(60.0, 400.0, r));
    return vec4<f32>(c, alpha);
}

// --- ビル ---
struct BIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    // インスタンス: 中心 (x, z), 半幅 (x, z) / 高さ, 種, 色の割り当て
    @location(2) center_size: vec4<f32>,
    @location(3) height_seed: vec4<f32>,
};

struct BOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) local: vec3<f32>,
    @location(3) size: vec3<f32>,
    @location(4) @interpolate(flat) seed: vec2<f32>,
};

@vertex
fn vs_building(v: BIn) -> BOut {
    let size = vec3<f32>(v.center_size.z * 2.0, v.height_seed.x, v.center_size.w * 2.0);
    let local = v.pos * size; // 底面中心が原点の単位立方体 (y 0..1)
    let world = vec3<f32>(v.center_size.x, 0.0, v.center_size.y) + local;
    var o: BOut;
    o.world = world;
    o.normal = v.normal;
    o.local = local;
    o.size = size;
    o.seed = v.height_seed.yz;
    o.clip = g.view_proj * vec4<f32>(world, 1.0);
    return o;
}

@fragment
fn fs_building(i: BOut) -> @location(0) vec4<f32> {
    // 補間で法線がわずかに揺れるとハッシュが画素ごとに変わるので丸める
    let n = round(i.normal);
    let power = g.params.y;
    let t = g.params.x;
    let seed = i.seed.x;
    // 面上の座標 (横, 縦) と面の幅
    var uv: vec2<f32>;
    var width: f32;
    if (abs(n.x) > 0.5) {
        uv = vec2<f32>(i.local.z + i.size.z * 0.5, i.local.y);
        width = i.size.z;
    } else if (abs(n.z) > 0.5) {
        uv = vec2<f32>(i.local.x + i.size.x * 0.5, i.local.y);
        width = i.size.x;
    } else {
        uv = vec2<f32>(i.local.x + i.size.x * 0.5, i.local.z + i.size.z * 0.5);
        width = i.size.x;
    }
    let base = g.base_color.rgb;
    let accent = g.accent_color.rgb;
    var c = base * 0.012 + vec3<f32>(0.006, 0.007, 0.012);
    // 立面の淡い縦グラデーション
    c += base * 0.03 * (1.0 - i.local.y / max(i.size.y, 1.0));

    if (abs(n.y) < 0.5) {
        // 窓: 1 区画 = 幅 28 × 高さ 36 (MMD 単位)
        let cell = vec2<f32>(28.0, 36.0);
        let q = uv / cell;
        let id = floor(q);
        let f = fract(q);
        // 窓の縁を画素幅でぼかし、遠くて細かすぎる所は平均の明るさに置き換える (ちらつき防止)
        let fw = max(fwidth(q), vec2<f32>(1e-4));
        let px = vec2<f32>(0.5) * fw;
        let pane_x = smoothstep(0.18 - px.x, 0.18 + px.x, f.x) * (1.0 - smoothstep(0.82 - px.x, 0.82 + px.x, f.x));
        let pane_y = smoothstep(0.25 - px.y, 0.25 + px.y, f.y) * (1.0 - smoothstep(0.78 - px.y, 0.78 + px.y, f.y));
        let far = smoothstep(0.25, 0.6, max(fw.x, fw.y));
        let h = hash21(id + vec2<f32>(seed * 17.0, seed * 3.1) + n.xz * 7.0);
        // 点灯率は演出の出力に連動 (サビで増光、間奏で減光)
        let lit_ratio = 0.12 + 0.55 * power;
        let flick = hash21(id + floor(t * 1.5 + h * 10.0));
        let lit_near = step(h, lit_ratio) * (0.65 + 0.35 * step(0.08, flick));
        let pane = mix(pane_x * pane_y, 0.34, far);
        let lit = mix(lit_near, lit_ratio * 0.85, far);
        let warm = mix(vec3<f32>(1.0, 0.85, 0.65), vec3<f32>(0.8, 0.9, 1.0), hash21(id * 1.7 + seed));
        let tint = mix(mix(warm, base * 1.6 + 0.2, step(0.6, i.seed.y)), mix(vec3<f32>(0.9, 0.85, 0.75), base * 1.6 + 0.2, i.seed.y), far);
        c += pane * lit * tint * 0.55;
        // ネオンの縁取り (縦の稜線と屋上の縁)
        let edge_d = min(min(uv.x, width - uv.x), i.size.y - uv.y);
        let edge = exp(-max(edge_d, 0.0) * 0.35);
        let edge_col = mix(base, accent, step(0.5, fract(seed * 7.3)));
        c += edge_col * edge * (0.35 + 0.9 * power);
        // スキャンライン: 下から上へ流れる帯
        let scan_y = fract(g.screen.w + seed * 0.07) * (i.size.y + 300.0) - 150.0;
        let band = exp(-pow((uv.y - scan_y) * 0.05, 2.0));
        c += base * band * (0.15 + 0.5 * power);
    } else {
        // 屋上: 縁だけ光らせる
        let ed = min(min(uv.x, i.size.x - uv.x), min(uv.y, i.size.z - uv.y));
        c += accent * exp(-max(ed, 0.0) * 0.4) * (0.2 + 0.6 * power);
    }
    // 拍で全体がわずかに脈打つ
    c *= 1.0 + 0.25 * g.params.z * power;
    c = apply_fog(c, i.world);
    return vec4<f32>(tame_background(c, i.clip.xy), 1.0);
}
