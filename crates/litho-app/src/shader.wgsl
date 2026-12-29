struct ViewportUniforms {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    light_dir: vec4<f32>,
    light_color: vec4<f32>,
    thickness_bounds: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u: ViewportUniforms;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) thickness: f32,
};

struct VertexOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) thickness: f32,
};

@vertex
fn vs_main(in: VertexIn) -> VertexOut {
    var out: VertexOut;
    out.clip_position = u.view_proj * vec4<f32>(in.position, 1.0);
    out.world_pos = in.position;
    out.world_normal = in.normal;
    out.thickness = in.thickness;
    return out;
}

fn linear_to_srgb(color: vec3<f32>) -> vec3<f32> {
    let clamped = clamp(color, vec3<f32>(0.0), vec3<f32>(1.0));
    return pow(clamped, vec3<f32>(1.0 / 2.2));
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let normal = normalize(in.world_normal);
    let view_dir = normalize(u.camera_pos.xyz - in.world_pos);
    let key_dir = normalize(u.light_dir.xyz);

    let ndotl = max(dot(normal, key_dir), 0.0);
    let fill_dir = normalize(vec3<f32>(-key_dir.x * 0.6, 0.35, abs(key_dir.z) * 0.7));
    let fill = max(dot(normal, fill_dir), 0.0);
    let fresnel = pow(1.0 - max(dot(normal, view_dir), 0.0), 3.0);

    var linear_color: vec3<f32>;

    if u.light_color.w > 1.5 {
        // WhitePlastic inspection mode: pure matte PLA filament relief shading.
        let plastic_albedo = vec3<f32>(0.93, 0.92, 0.90);
        let shade = 0.24 + 0.62 * ndotl + 0.14 * fill + 0.06 * fresnel;
        linear_color = plastic_albedo * shade;
    } else {
        // Backlit Beer-Lambert subsurface transmission.
        let mu = max(u.light_dir.w, 0.0);
        let atten = exp(-mu * max(in.thickness, 0.0));
        let transmitted = clamp(
            u.light_color.rgb * atten * u.thickness_bounds.z,
            vec3<f32>(0.0),
            vec3<f32>(1.0),
        );

        // Subtle front-surface Lambertian relief shading blended with subsurface transmission
        // so both 3D surface ridges and backlit image tones remain legible.
        let front_relief = 0.12 + 0.25 * ndotl + 0.04 * fresnel;
        let relief_tint = vec3<f32>(0.96, 0.95, 0.94) * front_relief;
        linear_color = clamp(transmitted * 0.88 + relief_tint * 0.22, vec3<f32>(0.0), vec3<f32>(1.0));
    }

    let out_rgb = select(linear_to_srgb(linear_color), clamp(linear_color, vec3<f32>(0.0), vec3<f32>(1.0)), u.thickness_bounds.w > 0.5);
    return vec4<f32>(out_rgb, 1.0);
}
