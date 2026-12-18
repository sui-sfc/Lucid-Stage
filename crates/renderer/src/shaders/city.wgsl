// SCAN CITY 3D HDR 背景シェーダー（`sui-sfc/Lucid` の `city.wgsl` 継承）
//
// 1. 建物の面 (`vs_face` / `fs_face`): 漆黒のモノリス遮蔽面＋微かな走査光＋ステージ床面の接地シャドウ
// 2. 線 (`vs_line` / `fs_line`): スクリーン空間アンチエイリアスリボン（稜線・階線・道路・線路・格子・電車・ステージリング）
// 3. 点 (`vs_point` / `fs_point`): 壁面・屋上・路面のライダースパークル粒子＋街路を走る車・歩行者

struct CityUniform {
    view_proj: mat4x4<f32>,
    // xyz = camera_pos, w = time
    cam_time: vec4<f32>,
    // x = intensity (climax-budgeted), y = beat_pulse, z = scan_radius, w = window_density (sparkle density)
    stage_fx: vec4<f32>,
    // x = width, y = height, z = max_luma, w = is_final_chorus (0/1)
    screen_cfg: vec4<f32>,
    // x = downbeat_pulse, y = low_band, z = mid_band, w = high_band
    audio_bands: vec4<f32>,
    // 直近4つの並走スキャン波の半径・強度
    scan_radii: vec4<f32>,
    scan_strengths: vec4<f32>,
    col_base: vec4<f32>,
    col_accent: vec4<f32>,
    col_sky_low: vec4<f32>,
    col_sky_high: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u: CityUniform;

const HEIGHT_W: f32 = 1.45;

fn hash1(x: f32) -> f32 {
    return fract(sin(x * 127.1 + 311.7) * 43758.5453);
}

// 中央セーフゾーン（モデルが立つ中央下部）の過度な発光を穏やかに抑える (0.42..1.0)
fn safe_zone_damp(frag_xy: vec2<f32>) -> f32 {
    let uv = frag_xy / max(u.screen_cfg.xy, vec2<f32>(1.0, 1.0));
    let dx = (uv.x - 0.5) / 0.19;
    let dy = (uv.y - 0.68) / 0.34;
    let r2 = dx * dx + dy * dy;
    return mix(0.42, 1.0, smoothstep(0.35, 1.25, r2));
}

// ステージ中心から水平距離＋高さで駆け上がるスキャン距離
fn scan_dist(p: vec3<f32>) -> f32 {
    return length(p.xz) + HEIGHT_W * max(p.y, 0.0);
}

// x = 前線 (シャープな白熱帯), y = 通った直後の余韻, z = ベース定常輝度 (リセットによる段差を無くすため連続値)
fn scan_light(p: vec3<f32>) -> vec3<f32> {
    let d = scan_dist(p);
    let band = 10.0 + 7.0 * u.stage_fx.x;
    var front = 0.0;
    var wake = 0.0;
    for (var i = 0; i < 4; i = i + 1) {
        let s = u.scan_strengths[i];
        if (s > 0.0005) {
            let x = u.scan_radii[i] - d;
            var f_i = 0.0;
            if (x < 0.0) {
                f_i = exp(-(x * x) / (band * band * 0.055));
            } else {
                f_i = exp(-(x * x) / (band * band));
            }
            let w_i = select(0.0, exp(-x / 48.0), x > 0.0);
            let strength = s * (1.25 - 0.25 * s) * (0.85 + 0.45 * u.stage_fx.x);
            front = max(front, f_i * strength);
            wake = max(wake, w_i * strength);
        }
    }
    return vec3<f32>(front, wake, 0.78);
}

// 遠景フォグ（地平線外まで光波が届くよう減衰距離を拡大）
fn distance_fog(p: vec3<f32>) -> f32 {
    let dist = length(p - u.cam_time.xyz);
    let k = max(dist - 65.0, 0.0) / 235.0;
    return exp(-k * k * 1.15);
}

fn to_px(clip: vec4<f32>) -> vec2<f32> {
    return (clip.xy / clip.w * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5)) * u.screen_cfg.xy;
}

fn from_px(px: vec2<f32>, clip: vec4<f32>) -> vec4<f32> {
    let ndc = (px / u.screen_cfg.xy - vec2<f32>(0.5)) * vec2<f32>(2.0, -2.0);
    return vec4<f32>(ndc * clip.w, clip.z, clip.w);
}

// 線や点を面より少しカメラ側へ引き寄せて Z-fighting を防ぐ
fn pull_toward_cam(p: vec3<f32>) -> vec3<f32> {
    let v = u.cam_time.xyz - p;
    let l = length(v);
    return p + v / max(l, 1e-3) * min(0.05 + 0.004 * l, l * 0.45);
}

fn band_energy(spec_band: f32) -> f32 {
    if (spec_band < 0.7) {
        return u.audio_bands.y;
    } else if (spec_band < 1.4) {
        return u.audio_bands.z;
    }
    return u.audio_bands.w;
}

// ───────────────────────── 1. 建物の遮蔽面とステージ床 ─────────────────────────

struct FaceIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv_meta: vec4<f32>,
};

struct FaceOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv_meta: vec4<f32>,
};

@vertex
fn vs_face(in: FaceIn) -> FaceOut {
    var out: FaceOut;
    out.pos = u.view_proj * vec4<f32>(in.position, 1.0);
    out.world = in.position;
    out.normal = in.normal;
    out.uv_meta = in.uv_meta;
    return out;
}

@fragment
fn fs_face(in: FaceOut) -> @location(0) vec4<f32> {
    let mat = in.uv_meta.z;
    let sl = scan_light(in.world);
    let fog_k = distance_fog(in.world);
    let wave_fog = mix(fog_k, max(fog_k, 0.50), clamp(sl.x, 0.0, 1.0) * 0.7);
    let damp = safe_zone_damp(in.pos.xy);
    let intensity = u.stage_fx.x;

    // ステージ床面プレート (y = 0)
    if (mat > 1.5) {
        let r = length(in.world.xz);
        let floor_grad = exp(-r / 75.0) * 0.70 + 0.14;
        let center_shadow = smoothstep(1.0, 5.2, r);
        let floor_dark = vec3<f32>(0.004, 0.007, 0.013);
        let sheen = mix(u.col_base.rgb, u.col_accent.rgb, 0.12)
            * floor_grad
            * center_shadow
            * (0.025 + 0.065 * intensity);
        let wave = mix(u.col_base.rgb, u.col_accent.rgb, 0.45)
            * (sl.x * 0.26 + sl.y * 0.085)
            * damp;
        let col = mix(u.col_sky_high.rgb, floor_dark + sheen + wave, wave_fog);
        return vec4<f32>(col, 1.0);
    }

    // ビル本体: 漆黒のモノリス遮蔽面＋走査光が当たった箇所のほのかな輪郭反射
    let n = normalize(in.normal);
    let shade = 0.65 + 0.35 * max(dot(n, normalize(vec3<f32>(0.3, 0.85, 0.45))), 0.0);
    let accent_mix = in.uv_meta.w * 0.45;
    let tint = mix(u.col_base.rgb, u.col_accent.rgb, accent_mix);
    let dark_body = vec3<f32>(0.004, 0.006, 0.011) * shade;
    let scan_wash = tint
        * (0.012 + 0.032 * sl.y + (0.06 + 0.14 * intensity) * sl.x)
        * damp;
    let col = mix(u.col_sky_high.rgb, dark_body + scan_wash, wave_fog);
    return vec4<f32>(col, 1.0);
}

// ───────────────────────── 2. スクリーン空間アンチエイリアス線分 ─────────────────────────

struct LineOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) across: f32,
    @location(2) half_w: f32,
    @location(3) kind_layer: vec2<f32>,
    @location(4) bld_meta: vec4<f32>,
};

@vertex
fn vs_line(
    @builtin(vertex_index) vid: u32,
    @location(0) a: vec4<f32>,
    @location(1) b: vec4<f32>,
    @location(2) c: vec4<f32>,
) -> LineOut {
    var o: LineOut;
    let layer = a.w;
    let kind = b.w;
    let pa = pull_toward_cam(a.xyz);
    let pb = pull_toward_cam(b.xyz);
    var ca = u.view_proj * vec4<f32>(pa, 1.0);
    var cb = u.view_proj * vec4<f32>(pb, 1.0);

    let near = 0.3;
    if (ca.w < near && cb.w < near) {
        o.pos = vec4<f32>(2.0, 2.0, 2.0, 1.0);
        return o;
    }
    var wa = pa;
    var wb = pb;
    if (ca.w < near) {
        let k = (near - ca.w) / (cb.w - ca.w);
        ca = mix(ca, cb, k);
        wa = mix(pa, pb, k);
    } else if (cb.w < near) {
        let k = (near - cb.w) / (ca.w - cb.w);
        cb = mix(cb, ca, k);
        wb = mix(pb, pa, k);
    }

    let sa = to_px(ca);
    let sb = to_px(cb);
    var dir = sb - sa;
    let len = length(dir);
    dir = select(vec2<f32>(1.0, 0.0), dir / max(len, 1e-4), len > 1e-4);
    let nrm = vec2<f32>(-dir.y, dir.x);

    // 種類ごとのスクリーン太さ (px)
    var wpx = 0.72;
    if (kind < 0.5) {
        wpx = 0.90; // ビル稜線
    } else if (kind < 1.5) {
        wpx = 0.48; // 階層ワイヤーフレーム
    } else if (kind < 2.5) {
        wpx = 0.62; // 道路縁石・破線
    } else if (kind < 3.5) {
        wpx = 0.72; // 線路・枕木
    } else if (kind < 4.5) {
        wpx = 0.42; // 地図格子
    } else if (kind < 5.5) {
        wpx = 0.80; // 電車
    } else {
        wpx = 0.78; // ステージ接地リング
    }

    let hw = wpx + 0.65;
    var corner = array<vec2<f32>, 6>(
        vec2<f32>(0.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    );
    let q = corner[vid];
    let ext = dir * (hw * (q.x * 2.0 - 1.0));
    let px = mix(sa, sb, q.x) + nrm * q.y * (hw + 1.0) + ext;
    let clip = mix(ca, cb, q.x);

    o.pos = from_px(px, clip);
    o.world = mix(wa, wb, q.x);
    o.across = q.y * (hw + 1.0);
    o.half_w = hw;
    o.kind_layer = vec2<f32>(kind, layer);
    o.bld_meta = c;
    return o;
}

@fragment
fn fs_line(in: LineOut) -> @location(0) vec4<f32> {
    let aa = clamp(in.half_w - abs(in.across) + 0.5, 0.0, 1.0);
    if (aa < 0.01) {
        discard;
    }

    let kind = in.kind_layer.x;
    let intensity = u.stage_fx.x;
    let beat = u.stage_fx.y;
    let downbeat = u.audio_bands.x;
    let is_final = u.screen_cfg.w;
    let sl = scan_light(in.world);
    let damp = safe_zone_damp(in.pos.xy);
    let fog_k = distance_fog(in.world);

    var base = 0.35;
    if (kind < 0.5) {
        base = 0.65;
    } else if (kind < 1.5) {
        base = 0.26;
    } else if (kind < 2.5) {
        base = 0.36;
    } else if (kind < 3.5) {
        base = 0.48;
    } else if (kind < 4.5) {
        base = 0.11;
    } else if (kind < 5.5) {
        base = 0.85;
    } else {
        base = 0.78;
    }

    // 中央ステージ円内では道路・格子線を滑らかに減衰してステージリングを際立たせる
    var plaza_mask = 1.0;
    if (kind > 1.5 && kind < 4.5) {
        plaza_mask = smoothstep(18.0, 24.5, length(in.world.xz));
    }

    let accent_flag = in.bld_meta.z;
    var wire_col = mix(u.col_base.rgb, u.col_accent.rgb, accent_flag * 0.85);
    if (kind > 5.5) {
        wire_col = mix(u.col_base.rgb, u.col_accent.rgb, accent_flag * 0.9);
    }

    let b_energy = band_energy(in.bld_meta.y);
    let pulse_gain = 0.72 + 0.75 * intensity + 0.25 * beat + 0.25 * b_energy * intensity;
    var col = wire_col * base * (sl.z + 0.95 * sl.y) * pulse_gain;

    // 電車は走査が無くても車内の明かりで見える
    if (kind > 4.5 && kind < 5.5) {
        col = col + mix(u.col_base.rgb, vec3<f32>(1.0, 0.95, 0.85), 0.55) * 0.45;
    }

    // ビート／ダウンビートの屋上・稜線ストロボ
    if (kind < 0.5 && beat > 0.05) {
        let top_h = smoothstep(in.bld_meta.x * 0.65, max(in.bld_meta.x, 1.0), in.world.y);
        let strobe = (beat * 0.5 + downbeat * 0.5) * intensity;
        col = col + vec3<f32>(0.92, 0.97, 1.0) * strobe * (0.20 + 0.90 * top_h) * base;
    }

    // スキャンライン前線: アクセント色の鮮烈な光帯＋白熱芯
    let front_power = sl.x * (0.95 + 0.75 * intensity + 0.45 * beat + 0.4 * is_final);
    col = col + u.col_accent.rgb * front_power * (1.2 + 1.1 * base);
    col = col + vec3<f32>(1.0, 0.96, 0.92) * pow(sl.x, 5.0) * (1.2 + 1.4 * intensity) * base;

    let wave_fog = mix(fog_k, max(fog_k, 0.50), clamp(sl.x, 0.0, 1.0) * 0.7);
    return vec4<f32>(col * aa * wave_fog * damp * plaza_mask, 0.0);
}

// ───────────────────────── 3. スパークル粒子 & 都市交通 ─────────────────────────

struct PointOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) col: vec3<f32>,
};

@vertex
fn vs_point(
    @builtin(vertex_index) vid: u32,
    @location(0) p: vec4<f32>,
    @location(1) v: vec4<f32>,
) -> PointOut {
    var o: PointOut;
    o.pos = vec4<f32>(2.0, 2.0, 2.0, 1.0);
    let kind = p.w;
    let t = u.cam_time.w;
    let intensity = u.stage_fx.x;
    let beat = u.stage_fx.y;
    let density = u.stage_fx.w;
    var world = p.xyz;
    var size = 1.65;
    var col = vec3<f32>(0.0);

    if (kind > 1.5 && kind < 3.5) {
        // 道路沿いを往復する歩行者と車
        let ph = fract(v.w + t * v.z);
        let k = 1.0 - abs(ph * 2.0 - 1.0);
        world = vec3<f32>(mix(p.x, v.x, k), p.y, mix(p.z, v.y, k));
        let sl = scan_light(world);
        let is_car = kind > 2.5;
        let car_col = mix(u.col_accent.rgb, vec3<f32>(1.0, 0.92, 0.80), 0.35);
        let ped_col = mix(u.col_base.rgb, vec3<f32>(0.90, 0.96, 1.0), 0.45);
        col = select(ped_col * 0.65, car_col * 1.15, is_car)
            * (0.55 + 0.85 * sl.y + 0.55 * intensity);
        size = select(1.25, 2.15, is_car);
    } else {
        // 壁面・屋上・路面: 走査の余韻と曲強度に応じて明滅するライダースパークル粒子
        let sl = scan_light(world);
        let tick = floor(t * 10.0);
        let keep = hash1(v.z * 733.0 + tick * 1.37);
        let wake_amt = sl.y * (0.65 + 0.55 * intensity);
        let thresh = clamp(0.06 + 0.24 * density + 0.48 * wake_amt, 0.0, 0.92);
        if (keep > thresh) {
            return o;
        }
        let hot = mix(
            u.col_base.rgb * 1.3,
            mix(u.col_accent.rgb * 1.6, vec3<f32>(1.0, 0.96, 0.90) * 1.8, sl.x),
            hash1(v.z * 19.0 + tick * 0.5),
        );
        let amp = (0.35 + 0.65 * intensity + 0.45 * wake_amt) * (0.7 + 0.3 * beat);
        col = hot * amp;
        size = 1.15 + 1.45 * wake_amt + 0.45 * intensity;
    }

    let pulled = pull_toward_cam(world);
    let clip = u.view_proj * vec4<f32>(pulled, 1.0);
    if (clip.w < 0.3) {
        return o;
    }

    var corner = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
    );
    let q = corner[vid];
    let px = to_px(clip) + q * (size + 1.0);
    o.pos = from_px(px, clip);
    o.local = q * (size + 1.0) / max(size, 0.5);
    let damp = safe_zone_damp(px);
    o.col = col * distance_fog(world) * damp;
    return o;
}

@fragment
fn fs_point(in: PointOut) -> @location(0) vec4<f32> {
    let r = length(in.local);
    let a = clamp(1.35 - r, 0.0, 1.0);
    if (a < 0.01) {
        discard;
    }
    return vec4<f32>(in.col * (a * a), 0.0);
}
