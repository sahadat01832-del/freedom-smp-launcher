// Improved transparency's cloud stages (`clouds.fsh` under OIT_*), appended to
// entity.wgsl after oit.wgsl. The clouds' vertex shader and draw are the
// classic ones; only the fragment colour goes through the three stages.

// The cloud's colour; it fades out towards the cloud fog end everywhere but in
// the depth bounds stage, which sees the unfaded alpha.
fn oit_cloud_color(in: Out, front: bool, fade: bool) -> vec4<f32> {
    let color = textureSample(atlas, atlas_sampler, in.uv) * select(in.back_color, in.color, front);
    let faded = 1.0 - linear_fog(in.spherical, 0.0, globals.fog_ends.y);
    var c_rgb = color.rgb;
    let style = globals.emissive_count.y;
    if style > 0u {
        let sun_len = length(globals.sun.xyz);
        let sun_dir = select(vec3(0.0, 1.0, 0.0), globals.sun.xyz / sun_len, sun_len > 1e-4);
        let day_f = clamp(sun_dir.y * 2.5 + 0.32, 0.0, 1.0);
        let sunset_f = clamp(1.0 - abs(sun_dir.y) * 3.8, 0.0, 1.0) * smoothstep(-0.25, 0.08, sun_dir.y);
        let top_f = smoothstep(0.65, 0.98, dot(c_rgb, vec3(0.3333)));
        let bot_c = mix(vec3(0.20, 0.24, 0.36), select(vec3(0.76, 0.80, 0.94), vec3(0.84, 0.86, 0.94), style == 2u), day_f);
        let top_c = mix(vec3(0.34, 0.40, 0.56), vec3(1.08, 1.06, 1.04), day_f);
        c_rgb = clamp(mix(mix(bot_c, top_c, top_f), vec3(1.10, 0.72, 0.48), sunset_f * 0.5), vec3(0.0), vec3(1.0));
    }
    return vec4(c_rgb, color.a * select(1.0, faded, fade));
}
@fragment fn fs_oit_cloud_bounds(in: Out, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let color = oit_cloud_color(in, front, false);
    if color.a < 0.01 { discard; }
    let linear = oit_linear_depth(in.clip.z);
    let opaque = select(0.0, in.clip.z, color.a > OIT_FULLY_OPAQUE_ALPHA);
    return vec4(-linear, linear, in.clip.z, opaque);
}
@fragment fn fs_oit_cloud_transmittance(in: Out, @builtin(front_facing) front: bool) -> OitCoefficients {
    let color = oit_cloud_color(in, front, true);
    return oit_add_transmittance(1.0 - color.a, in.clip.z, in.clip.xy);
}
@fragment fn fs_oit_cloud_accumulate(in: Out, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let color = oit_cloud_color(in, front, true);
    let seen = oit_sample_transmittance(vec2<i32>(in.clip.xy),
        oit_normalize_depth(in.clip.z, in.clip.xy), 1.0 - color.a);
    return vec4(color.rgb * color.a, color.a) * seen;
}
