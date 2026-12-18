// SCAN CITY 3D 背景シェーダー（Lucid 継承）
//
// - ビル本体: 暗い建築体＋曲構造連動の窓点灯＋スキャンライン波＋照明パルス
// - ネオン稜線: テーマの基調色＋アクセント色によるワイヤーフレーム輪郭
// - ステージ帯: 原点周囲の接地リング・床面反射・パースグリッド
// - 中央セーフゾーン: モデルが立つ中央下部の過度な光を柔らかく減衰
// - 明度上限 (max_luma): 背景輝度を制御し、前景モデルが埋もれないように保つ

struct CityUniform {
    view_proj: mat4x4<f32>,
    // xyz = camera_pos, w = time
    cam_time: vec4<f32>,
    // x = intensity (climax-budgeted), y = beat_pulse, z = scan_radius, w = window_density
    stage_fx: vec4<f32>,
    // x = width, y = height, z = max_luma, w = is_final_chorus (0/1)
    screen_cfg: vec4<f32>,
    // テーマ基調色 (rgb)
    col_base: vec4<f32>,
    // テーマアクセント色 (rgb)
    col_accent: vec4<f32>,
    // 空の下部グラデーション色 (rgb)
    col_sky_low: vec4<f32>,
    // 空の上部グラデーション色 (rgb)
    col_sky_high: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u: CityUniform;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv_meta: vec4<f32>,
};

struct VertexOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv_meta: vec4<f32>,
};

fn hash21(p: vec2<f32>) -> f32 {
    let q = fract(p * vec2<f32>(123.34, 456.21));
    let r = q + dot(q, q + 45.32);
    return fract(r.x * r.y);
}

fn luma_709(rgb: vec3<f32>) -> f32 {
    return dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// 背景の明度上限 (max_luma) を滑らかに適用し、前景モデルの視認性を保証する
fn apply_max_luma(rgb: vec3<f32>, max_luma: f32) -> vec3<f32> {
    let l = luma_709(rgb);
    if (l <= max_luma || l <= 1e-5) {
        return rgb;
    }
    let scale = max_luma / l;
    return rgb * scale;
}

// 中央セーフゾーン（モデルが立つ中央下部）で強い光・スキャンフラッシュを穏やかに抑える係数 (0.45..1.0)
fn safe_zone_damp(frag_xy: vec2<f32>) -> f32 {
    let uv = frag_xy / max(u.screen_cfg.xy, vec2<f32>(1.0, 1.0));
    let dx = (uv.x - 0.5) / 0.19;
    let dy = (uv.y - 0.68) / 0.34;
    let r2 = dx * dx + dy * dy;
    return mix(0.42, 1.0, smoothstep(0.35, 1.25, r2));
}

// スキャンライン波の強さ（ステージ中心から外周へ広がり、ビル壁面を駆け上がる）
fn scan_wave_intensity(world_pos: vec3<f32>) -> f32 {
    let radial = length(world_pos.xz) + max(world_pos.y, 0.0) * 1.85;
    let diff = u.stage_fx.z - radial;
    let width = 7.5 + 5.0 * u.stage_fx.x;
    let front = exp(-(diff * diff) / (width * width));
    let trail = select(0.0, exp(-diff / 28.0) * 0.38, diff > 0.0);
    return clamp(front + trail, 0.0, 1.0);
}

// フルスクリーン空グラデーション（深度なし背景パス）
struct SkyOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_sky(@builtin(vertex_index) idx: u32) -> SkyOut {
    var pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let p = pos[idx];
    var out: SkyOut;
    out.clip_position = vec4<f32>(p, 0.9999, 1.0);
    out.uv = p * 0.5 + 0.5;
    return out;
}

@fragment
fn fs_sky(in: SkyOut) -> @location(0) vec4<f32> {
    let y = clamp(in.uv.y, 0.0, 1.0);
    let base_sky = mix(u.col_sky_low.rgb, u.col_sky_high.rgb, smoothstep(0.18, 0.92, y));
    // 地平線付近にテーマ色の淡いライブグロー
    let horizon = exp(-abs(y - 0.36) * 7.5);
    let glow = mix(u.col_base.rgb, u.col_accent.rgb, 0.25 + 0.25 * u.screen_cfg.w)
        * horizon
        * (0.06 + 0.14 * u.stage_fx.x + 0.05 * u.stage_fx.y);
    let rgb = apply_max_luma(base_sky + glow, u.screen_cfg.z * 0.55);
    return vec4<f32>(rgb, 1.0);
}

@vertex
fn vs_city(in: VertexIn) -> VertexOut {
    var out: VertexOut;
    out.clip_position = u.view_proj * vec4<f32>(in.position, 1.0);
    out.world_pos = in.position;
    out.world_normal = in.normal;
    out.uv_meta = in.uv_meta;
    return out;
}

@fragment
fn fs_city_solid(in: VertexOut) -> @location(0) vec4<f32> {
    let mat = in.uv_meta.z;
    let dist_cam = length(in.world_pos - u.cam_time.xyz);
    let fog = smoothstep(55.0, 230.0, dist_cam);
    let fog_col = u.col_sky_low.rgb * (1.1 + 0.5 * u.stage_fx.x);

    // シルエットプレビュー（背景明度上限の影響を受けずモデル視認性を正確に再現）
    if (mat > 2.5) {
        let n = normalize(in.world_normal);
        let view_dir = normalize(u.cam_time.xyz - in.world_pos);
        let rim = pow(1.0 - max(dot(n, view_dir), 0.0), 2.4);
        let core = vec3<f32>(0.03, 0.04, 0.06);
        let rim_col = mix(u.col_base.rgb, vec3<f32>(1.0), 0.55) * rim * 0.85;
        return vec4<f32>(core + rim_col, 1.0);
    }

    let damp = safe_zone_damp(in.clip_position.xy);
    let scan = scan_wave_intensity(in.world_pos);
    let intensity = u.stage_fx.x;
    let beat = u.stage_fx.y;

    // ステージ帯・床面プレート (y = 0)
    if (mat > 1.5) {
        let r = length(in.world_pos.xz);
        // ステージ帯の同心円接地感と微弱な反射光
        let stage_disk = 1.0 - smoothstep(18.0, 27.0, r);
        let center_shadow = smoothstep(1.2, 4.8, r);
        let floor_base = mix(vec3<f32>(0.012, 0.016, 0.024), vec3<f32>(0.025, 0.038, 0.052), stage_disk);
        let sheen = u.col_base.rgb * stage_disk * center_shadow * (0.04 + 0.08 * intensity);
        let wave_glow = mix(u.col_base.rgb, u.col_accent.rgb, 0.25) * scan * (0.08 + 0.14 * intensity) * damp;
        let col = mix(floor_base + sheen + wave_glow, fog_col, fog * 0.85);
        return vec4<f32>(apply_max_luma(col, u.screen_cfg.z), 1.0);
    }

    // 3D ビル本体（窓点灯＋スキャン波＋垂直グラデーション）
    let n = normalize(in.world_normal);
    // 頂点補間の微小誤差による窓のちらつきを防ぐためビル ID を整数量子化する
    let seed = round(in.uv_meta.w * 100.0);
    let wall_u = in.uv_meta.x;
    let wall_v = in.uv_meta.y;

    // 暗い建築ベース（ビル同士が重なっても破綻しない立体感）
    let shade = 0.52 + 0.48 * max(dot(n, normalize(vec3<f32>(0.3, 0.8, 0.5))), 0.0);
    var col = vec3<f32>(0.014, 0.020, 0.032) * shade;

    // 側面 (wall_v >= 0.0) のみ窓を描画
    if (wall_v >= 0.0) {
        let cell_w = 1.85;
        let cell_h = 2.85;
        let cell_id = floor(vec2<f32>(wall_u / cell_w, wall_v / cell_h));
        let cell_uv = fract(vec2<f32>(wall_u / cell_w, wall_v / cell_h));
        let in_win = step(0.16, cell_uv.x) * step(cell_uv.x, 0.84)
            * step(0.28, cell_uv.y) * step(cell_uv.y, 0.78);

        let rnd = hash21(cell_id + vec2<f32>(seed * 0.37, seed * 0.19));
        let rnd2 = hash21(cell_id * 1.7 + vec2<f32>(seed * 0.13 + 7.0, seed * 0.29 + 3.0));
        let flicker = 0.90 + 0.10 * sin(u.cam_time.w * (1.5 + rnd * 2.5) + rnd * 6.283);
        // 曲構造連動の窓点灯率 (window_density)
        let lit = step(1.0 - u.stage_fx.w, rnd) * in_win;
        // 窓色は基調・アクセント・白の 3 色以内
        let is_accent = step(0.84, rnd2);
        let is_white = step(0.93, fract(rnd * 7.31 + rnd2));
        var win_col = mix(u.col_base.rgb, u.col_accent.rgb, is_accent);
        win_col = mix(win_col, vec3<f32>(0.96, 0.98, 1.0), is_white * (0.45 + 0.45 * u.screen_cfg.w));

        let win_energy = (0.14 + 0.34 * intensity + 0.12 * beat) * flicker * damp;
        col += win_col * lit * win_energy;

        // スキャン波が通過する壁面を一瞬ハイライト
        let scan_col = mix(u.col_base.rgb, vec3<f32>(1.0), 0.30 * u.screen_cfg.w);
        col += scan_col * scan * (0.12 + 0.28 * intensity) * damp;
    }

    let final_rgb = mix(col, fog_col, fog * 0.78);
    return vec4<f32>(apply_max_luma(final_rgb, u.screen_cfg.z), 1.0);
}

@fragment
fn fs_city_line(in: VertexOut) -> @location(0) vec4<f32> {
    let mat = in.uv_meta.z;
    let seed = in.uv_meta.w;
    let dist_cam = length(in.world_pos - u.cam_time.xyz);
    let fog = smoothstep(65.0, 220.0, dist_cam);
    let damp = safe_zone_damp(in.clip_position.xy);
    let scan = scan_wave_intensity(in.world_pos);
    let intensity = u.stage_fx.x;
    let beat = u.stage_fx.y;

    var line_col = mix(u.col_base.rgb, u.col_accent.rgb, step(0.75, fract(seed * 7.13)));
    var brightness = 0.0;

    if (mat > 1.5) {
        // ステージ帯リング・床面グリッド線
        let r = length(in.world_pos.xz);
        let on_stage = 1.0 - smoothstep(18.0, 26.0, r);
        brightness = (0.12 + 0.24 * seed) * (0.55 + 0.45 * intensity) + scan * 0.35;
        brightness *= mix(0.65, 1.25, on_stage);
    } else {
        // ビル稜線・ネオンリブ
        brightness = (0.18 + 0.34 * intensity + 0.18 * beat + 0.42 * scan) * damp;
        if (u.screen_cfg.w > 0.5) {
            line_col = mix(line_col, vec3<f32>(1.0), 0.22 * scan);
        }
    }

    let rgb = mix(line_col * brightness, u.col_sky_low.rgb, fog * 0.85);
    return vec4<f32>(apply_max_luma(rgb, u.screen_cfg.z), 1.0);
}
