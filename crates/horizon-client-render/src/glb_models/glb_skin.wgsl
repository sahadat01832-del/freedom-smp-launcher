// Freedom SMP Auto-LOD 3D .glb skinned mesh shader.
// WGSL is the source of truth; the CI naga test validates SPIR-V, HLSL (DX12),
// GLSL ES 300 (Android GLES3 / PowerVR / Mali) and MSL output.

struct GlbGlobals {
    view_proj: mat4x4<f32>,
    view: mat4x4<f32>,
    fog_color: vec4<f32>,
    // x: environmental fog start, y: environmental fog end,
    // z: render-distance fog start, w: render-distance fog end.
    fog: vec4<f32>,
};

@group(0) @binding(0) var<uniform> globals: GlbGlobals;

struct Avatar {
    // Strictly 64 GPU-safe joints so OpenGL ES 3 / PowerVR / Mali uniform limits
    // are never exceeded (extra glTF bones are remapped to their parent joint).
    joints: array<mat4x4<f32>, 64>,
    model: mat4x4<f32>,
    // x: block+sky light 0..1, y: skinning enabled (1/0), z: unused, w: unused.
    params: vec4<f32>,
};

@group(1) @binding(0) var<uniform> avatar: Avatar;

@group(2) @binding(0) var base_color_tex: texture_2d<f32>;
@group(2) @binding(1) var base_color_sampler: sampler;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) joints: vec4<u32>,
    @location(4) weights: vec4<f32>,
};

struct VertexOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) light: f32,
    @location(2) view_depth: f32,
};

@vertex
fn vs(in: VertexIn) -> VertexOut {
    var local_pos = vec4<f32>(in.position, 1.0);
    if (avatar.params.y > 0.5) {
        let p = vec4<f32>(in.position, 1.0);
        let j0 = min(in.joints.x, 63u);
        let j1 = min(in.joints.y, 63u);
        let j2 = min(in.joints.z, 63u);
        let j3 = min(in.joints.w, 63u);
        let w = in.weights;
        let skinned = (avatar.joints[j0] * p) * w.x
            + (avatar.joints[j1] * p) * w.y
            + (avatar.joints[j2] * p) * w.z
            + (avatar.joints[j3] * p) * w.w;
        local_pos = vec4<f32>(skinned.xyz, 1.0);
    }
    let world_pos = avatar.model * local_pos;
    var out: VertexOut;
    out.clip_position = globals.view_proj * world_pos;
    out.uv = in.uv;
    out.light = avatar.params.x;
    out.view_depth = -(globals.view * world_pos).z;
    return out;
}

@fragment
fn fs(in: VertexOut) -> @location(0) vec4<f32> {
    let tex = textureSample(base_color_tex, base_color_sampler, in.uv);
    // Minecraft-style alpha cutout so hair/fringe/cloth cutouts render cleanly
    // in the opaque pass without sorting artifacts.
    if (tex.a < 0.1) {
        discard;
    }
    // Match Minecraft's live block-light + sky-light so 3D avatars never glow
    // neon inside dark caves or at night.
    let lit = mix(0.28, 1.0, clamp(in.light, 0.0, 1.0));
    var color = vec4<f32>(tex.rgb * lit, 1.0);
    let env_end = globals.fog.y;
    let env_start = globals.fog.x;
    let env_fog = select(0.0, 1.0, env_start < env_end)
        * clamp((in.view_depth - env_start) / max(env_end - env_start, 0.001), 0.0, 1.0);
    let dist_fog = clamp(
        (in.view_depth - globals.fog.z) / max(globals.fog.w - globals.fog.z, 0.001),
        0.0,
        1.0,
    );
    let fog_amount = clamp(max(env_fog, dist_fog), 0.0, 1.0);
    color = vec4<f32>(mix(color.rgb, globals.fog_color.rgb, fog_amount), 1.0);
    return color;
}
