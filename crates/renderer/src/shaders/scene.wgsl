struct CameraUniform {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u_camera: CameraUniform;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
};

struct VertexOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_normal: vec3<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_main(in: VertexIn) -> VertexOut {
    var out: VertexOut;
    out.clip_position = u_camera.view_proj * vec4<f32>(in.position, 1.0);
    out.world_normal = in.normal;
    out.color = in.color;
    return out;
}

@fragment
fn fs_solid(in: VertexOut) -> @location(0) vec4<f32> {
    let n = normalize(in.world_normal);
    let light_dir = normalize(vec3<f32>(0.45, 0.85, 0.35));
    let ndotl = max(dot(n, light_dir), 0.0);
    let ambient = 0.32;
    let diffuse = 0.68 * ndotl;
    let rgb = in.color.rgb * (ambient + diffuse);
    return vec4<f32>(rgb, in.color.a);
}

@fragment
fn fs_unlit(in: VertexOut) -> @location(0) vec4<f32> {
    return in.color;
}
