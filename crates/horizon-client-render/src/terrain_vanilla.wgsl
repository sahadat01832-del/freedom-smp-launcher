// Terrain, sky and outline shaders, ported from the pinned vanilla
// terrain.vsh/fsh, fog.glsl and sample_lightmap.glsl.
struct Globals {
    view_proj: mat4x4<f32>,
    fog_color: vec4<f32>,
    // environmental start/end, render-distance start/end
    fog: vec4<f32>,
    sky_color: vec4<f32>,
    // x: sky darkening, y: game time, z: aspect, w: tan(fov/2)
    misc: vec4<f32>,
    inverse_view: mat4x4<f32>,
    sunrise: vec4<f32>,
    // xyz: sun direction, w: star brightness
    sun: vec4<f32>,
    // x: sky fog end, y: cloud fog end, z: dark disc flag
    fog_ends: vec4<f32>,
    // Atlas rects (u0, v0, width, height) of end_sky.png and end_portal.png.
    end_portal_sprites: array<vec4<f32>, 2>,
    // x: vanilla's GameTime ((game time % 24000 + partial tick) / 24000), z: how many
    // dynamic_lights are set
    time: vec4<f32>,
    // Atlas rect of the current destroy stage (read by entity.wgsl).
    crumbling_sprite: vec4<f32>,
    outline_params: vec4<f32>,
    // Horizon Extras' dynamic lights: camera-relative position and level (dynamic_light.rs).
    dynamic_lights: array<vec4<f32>, 16>,
    colored_lights: array<array<vec4<f32>, 2>, 16>,
    colored_count: vec4<u32>,
    emissive_layers: array<vec4<u32>, 32>,
    emissive_count: vec4<u32>,
    // The sunrise fan's 16 triangles (gfx/sunrise_fan.rs): xyz the apex weight's normal, w the
    // triangle's volume with the camera; then each rim vertex's normal against the apex.
    sunrise_fan: array<vec4<f32>, 32>,
    // x: Options.textureFiltering (0 none, 1 RGSS, 2 anisotropic), y: the sprite arrays' width
    // in texels (vanilla's TextureSize).
    filtering: vec4<f32>,
}
@group(0) @binding(0) var<uniform> globals: Globals;
@group(0) @binding(1) var sprites: texture_2d_array<f32>;
@group(0) @binding(2) var sprite_sampler: sampler;
@group(0) @binding(3) var lightmap: texture_2d<f32>;
@group(0) @binding(4) var lightmap_sampler: sampler;
// Layers past the first array's SPRITE_SPLIT (2048, gfx.rs): mods' sprites.
@group(0) @binding(5) var sprites_1: texture_2d_array<f32>;
@group(0) @binding(6) var sprites_2: texture_2d_array<f32>;
@group(0) @binding(7) var sprites_3: texture_2d_array<f32>;
@group(0) @binding(8) var sprites_4: texture_2d_array<f32>;
@group(0) @binding(9) var sprites_5: texture_2d_array<f32>;
@group(0) @binding(10) var sprites_6: texture_2d_array<f32>;
@group(0) @binding(11) var sprites_7: texture_2d_array<f32>;
// Per block sprite (x the layer in its array, y the array), the brightness its
// pixels must reach to shine in HDR output: r where the bright parts shine, g
// where all of it does (gfx/hdr_stats.rs, measured from the sprite itself).
@group(0) @binding(12) var emission_thresholds: texture_2d<f32>;
// How many sprite arrays hold layers (a pipeline constant): 1 for vanilla,
// which then samples exactly as before.
override SPRITE_ARRAYS: u32 = 1u;
override SPRITE_SPLIT: u32 = 2048u;
// Specialize only when the renderer proves the matching frame state.
// 3 keeps the ordinary runtime texture-filter setting.
override TERRAIN_FILTERING: u32 = 3u;
override TERRAIN_FULLY_VISIBLE: bool = false;
// A sprite sampled with the given gradients, from whichever array holds its layer.
// Zero-bloat Vanilla hardware textureSample (no screen-space derivatives, no RGSS).
fn tile_uv(uv: vec2<f32>) -> vec2<f32> {
    return uv - max(ceil(uv) - 1.0, vec2(0.0));
}
fn sprite(tiled: vec2<f32>, layer: u32) -> vec4<f32> {
    let uv = tile_uv(tiled);
    let l = i32(layer % SPRITE_SPLIT);
    let array_index = layer / SPRITE_SPLIT;
    if SPRITE_ARRAYS == 1u { return textureSample(sprites, sprite_sampler, uv, l); }
    if array_index == 0u { return textureSample(sprites, sprite_sampler, uv, l); }
    if array_index == 1u { return textureSample(sprites_1, sprite_sampler, uv, l); }
    if array_index == 2u { return textureSample(sprites_2, sprite_sampler, uv, l); }
    if array_index == 3u { return textureSample(sprites_3, sprite_sampler, uv, l); }
    if array_index == 4u { return textureSample(sprites_4, sprite_sampler, uv, l); }
    if array_index == 5u { return textureSample(sprites_5, sprite_sampler, uv, l); }
    if array_index == 6u { return textureSample(sprites_6, sprite_sampler, uv, l); }
    return textureSample(sprites_7, sprite_sampler, uv, l);
}

struct TerrainOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) layer: u32,
    @location(2) color: vec4<f32>,
    @location(3) spherical: f32,
    @location(4) cylindrical: f32,
    // How the face shines in HDR output (mesher.rs's `EMISSION_BITS`): 0 not
    // at all, 1 to 4 the tier with its bright parts, 5 to 8 the tier all over.
    @location(5) @interpolate(flat) emission: u32,
    @location(6) @interpolate(flat) fade: u32,
    // A distant tile's tile-relative position, for its fade (`faded`).
    @location(7) local: vec3<f32>,
    // terrain.vsh's chunkVisibility: the section's fade-in, from 16 blocks out.
    @location(8) visibility: f32,
    // The camera-relative height, for the water mirror's cut at the plane.
    @location(9) height: f32,
    @location(10) @interpolate(flat) emissive_layer: u32,
}
// Whether a fading tile or section leaves this pixel out (gfx/lod.rs's
// `fade_code`, `fade_out_code`). It fades in, or out, chunk by chunk: each
// column of its own grid (`local`, the tile-relative position: 16 blocks,
// 2^level for coarse tiles) starts in turn over the first half of the fade
// and fades over the second, as a 4x4 ordered pattern in the face's plane,
// its unit the power of two of a block nearest 1.5 pixels, so it stays on
// the terrain as the camera moves. `dx` and `dy`: `local`'s screen
// derivatives.
fn faded(code: u32, local: vec3<f32>, clip_xy: vec2<f32>) -> bool {
    if code == 0u { return false; }
    let step = (code - 1u) % 129u;
    let out = step >= 64u;
    let progress = f32(select(step, step - 64u, out)) / 64.0;
    let size = exp2(f32(max((code - 1u) / 129u, 4u)));
    let cell = bitcast<vec2<u32>>(vec2<i32>(floor(local.xz / size)));
    var h = cell.x * 73856093u ^ cell.y * 19349663u;
    h = (h ^ (h >> 13u)) * 0x5bd1e995u;
    let start = f32((h ^ (h >> 15u)) & 1023u) / 2048.0;
    let ramp = clamp((progress - start) * 2.0, 0.0, 1.0);
    let shown = select(ramp, 1.0 - ramp, out);
    let p = vec2<u32>(clip_xy) & vec2(3u);
    let bayer = array<u32, 16>(0u, 8u, 2u, 10u, 12u, 4u, 14u, 6u, 3u, 11u, 1u, 9u, 15u, 7u, 13u, 5u);
    return (f32(bayer[p.y * 4u + p.x]) + 0.5) / 16.0 >= shown;
}
// A fading tile or section is drawn a hair toward the camera (depth is
// reversed: nearer is larger), the newer the more, so it wins where it draws
// over the solid tiles it replaces. Distant tiles go back by 0.2% of their
// distance, so near chunks win over tiles still under them (gfx/lod.rs's
// `previous`, columns not complete yet): near water lies a little below a
// tile's (vanilla's fluid corner heights), and under a smaller step the
// tile's drew over it, two waters, opaque. A tile's UV step is 1/32, a
// section's 1/32768 (`terrain_uv`).
fn fade_depth(clip: vec4<f32>, w: f32) -> vec4<f32> {
    if TERRAIN_FULLY_VISIBLE { return clip; }
    let code = fade_code(w);
    let tile = instance_step(w) > 0.001;
    var scale = select(1.0, 1.0 - 2e-3, tile);
    if code != 0u && (code - 1u) % 129u < 64u {
        scale *= 1.0 + 5e-6 * f32(64u - (code - 1u) % 129u);
    } else if code != 0u && !tile {
        // A section leaving (gfx/lod.rs's `HELD`, `fade_out_code`) goes 2% of
        // its distance toward the camera: far terrain's coarser blocks stand a
        // little out of the real ones, and the tile coming in under it hid it
        // at once, before its fade.
        scale *= 1.02;
    }
    return vec4(clip.xy, clip.z * scale, clip.w);
}
// Horizon Extras' dynamic lights (dynamic_light.rs): the block light, in the vertex's units
// (16 per level), a vertex at camera-relative `pos` gets from the frame's light sources, one
// level less per block. time.z of them are set: none when the extra is off, so no loop runs.
fn dynamic_block_light(pos: vec3<f32>) -> f32 {
    let count = min(u32(globals.time.z), 16u);
    var level = 0.0;
    for (var i = 0u; i < count; i++) {
        let l = globals.dynamic_lights[i];
        level = max(level, l.w - distance(pos, l.xyz));
    }
    return level * 16.0;
}
fn native_colored_light(pos: vec3<f32>) -> vec3<f32> {
    var rgb = vec3(0.0);
    for (var i = 0u; i < min(globals.colored_count.x, 16u); i++) {
        let at = globals.colored_lights[i][0];
        let color = globals.colored_lights[i][1];
        rgb += color.rgb * max(0.0, 1.0 - distance(pos, at.xyz) / at.w) * color.a;
    }
    return min(rgb, vec3(1.0));
}
fn sample_lightmap(sky: f32, block: f32) -> vec4<f32> {
    let uv = vec2(block, sky) * 16.0;
    return textureSampleLevel(lightmap, lightmap_sampler,
        clamp(uv / 256.0 + 0.5 / 16.0, vec2(0.5 / 16.0), vec2(15.5 / 16.0)), 0.0);
}
// mesher.rs's TerrainVertex holds the UV in fixed point; the instance's
// origin.w is the step: 1/32768 per unit for sections (a power of two on an
// integer below 2^24, so it decodes exactly), 1/32 per block for distant
// terrain tiles (TerrainVertex::tiled). A fading tile negates it past its
// dither code (gfx/lod.rs's `instance`): the step is the fraction either way.
fn terrain_uv(packed: vec2<u32>, w: f32, color: vec4<f32>) -> vec2<f32> {
    let alpha = u32(round(clamp(color.a, 0.0, 1.0) * 255.0));
    if (alpha >> 4u) >= 14u {
        return vec2<f32>(packed) / 32.0;
    }
    return vec2<f32>(packed) * instance_step(w);
}
// A whole section's step (a power of two) carries its fade-in in the mantissa's 23 bits, as
// `1 - visibility` (gfx.rs's `section_instance`): masked off, the step; the rest is
// `RenderSection.getVisibility`. A fading one (negative) is fully visible.
fn instance_step(w: f32) -> f32 {
    if w > 0.0 {
        return bitcast<f32>(bitcast<u32>(w) & 0xff800000u);
    }
    return fract(abs(w));
}
fn instance_visibility(w: f32) -> f32 {
    if TERRAIN_FULLY_VISIBLE { return 1.0; }
    if w > 0.0 {
        return 1.0 - f32(bitcast<u32>(w) & 0x7fffffu) / 8388608.0;
    }
    return 1.0;
}
// A fading distant tile's dither code (gfx/lod.rs's `fade_code`), 0 when whole.
fn fade_code(w: f32) -> u32 {
    return u32(floor(max(-w, 0.0)));
}
@vertex fn vs_terrain(
    @location(0) position: vec3<f32>, @location(1) uv: vec2<u32>,
    @location(2) layer: u32, @location(3) color: vec4<f32>, @location(4) light: vec2<u32>,
    @location(5) origin: vec4<f32>) -> TerrainOut {
    return terrain_vertex(position, terrain_uv(uv, origin.w, color), layer, color, light, origin.xyz,
        origin.w);
}
fn opaque_quad(layer: u32, w: f32) -> bool {
    return (layer & 0x8000u) != 0u && fade_code(w) == 0u;
}
fn left_out() -> TerrainOut {
    var out: TerrainOut;
    out.clip = vec4(2.0, 2.0, 2.0, 1.0);
    return out;
}
@vertex fn vs_terrain_opaque(
    @location(0) position: vec3<f32>, @location(1) uv: vec2<u32>,
    @location(2) layer: u32, @location(3) color: vec4<f32>, @location(4) light: vec2<u32>,
    @location(5) origin: vec4<f32>) -> TerrainOut {
    if !opaque_quad(layer, origin.w) { return left_out(); }
    return terrain_vertex(position, terrain_uv(uv, origin.w, color), layer, color, light, origin.xyz,
        origin.w);
}
@vertex fn vs_terrain_cutout(
    @location(0) position: vec3<f32>, @location(1) uv: vec2<u32>,
    @location(2) layer: u32, @location(3) color: vec4<f32>, @location(4) light: vec2<u32>,
    @location(5) origin: vec4<f32>) -> TerrainOut {
    if opaque_quad(layer, origin.w) { return left_out(); }
    return terrain_vertex(position, terrain_uv(uv, origin.w, color), layer, color, light, origin.xyz,
        origin.w);
}
// Flat section draws (gfx/flat.rs): one draw per arena page over the frame's
// index list. A section's vertices fill whole 256-vertex blocks of its page:
// the block gives its resident slot, the slot its camera-relative origin.
fn terrain_vertex(position: vec3<f32>, uv: vec2<f32>, layer: u32, color: vec4<f32>,
    light: vec2<u32>, origin: vec3<f32>, w: f32) -> TerrainOut {
    let pos = position + origin;
    var out: TerrainOut;
    out.clip = fade_depth(globals.view_proj * vec4(pos, 1.0), w);
    out.local = position;
    out.uv = uv;
    out.layer = layer;
    out.emissive_layer = 0xffffffffu;
    for (var i = 0u; i < min(globals.emissive_count.x, 32u); i++) {
        if globals.emissive_layers[i].x == (layer & 0x7fffu) {
            out.emissive_layer = globals.emissive_layers[i].y;
            break;
        }
    }
    let block = max(f32(light.y), dynamic_block_light(pos));
    out.color = vec4(color.rgb, 1.0) * sample_lightmap(f32(light.x) / 16.0, block / 16.0);
    if globals.colored_count.x > 0u {
        out.color = vec4(min(out.color.rgb + color.rgb * native_colored_light(pos), vec3(1.0)), out.color.a);
    }
    out.emission = 15u - (u32(round(color.a * 255.0)) & 15u);
    out.height = pos.y;
    out.spherical = length(pos);
    // When P4-503 atmospheric horizon fog is active, soften vertical cylindrical
    // fade so ground beneath the player stays crisp when ascending at low RD.
    let v_scale = select(1.0, 0.45, (globals.emissive_count.z & 1u) != 0u);
    out.cylindrical = max(length(pos.xz), abs(pos.y) * v_scale);
    out.fade = fade_code(w);
    const CHUNK_FULLY_VISIBLE_RANGE: f32 = 16.0;
    out.visibility = 1.0;
    if !TERRAIN_FULLY_VISIBLE {
        out.visibility = mix(1.0, instance_visibility(w),
            clamp((length(pos) - CHUNK_FULLY_VISIBLE_RANGE) / CHUNK_FULLY_VISIBLE_RANGE, 0.0, 1.0));
    }
    return out;
}
fn linear_fog(d: f32, start: f32, end: f32) -> f32 {
    if d <= start { return 0.0; }
    if d >= end { return 1.0; }
    return (d - start) / (end - start);
}
fn apply_fog(color: vec4<f32>, spherical: f32, cylindrical: f32) -> vec4<f32> {
    let f = max(linear_fog(spherical, globals.fog.x, globals.fog.y),
                linear_fog(cylindrical, globals.fog.z, globals.fog.w));
    let polish = globals.emissive_count.z;
    if (polish & 1u) != 0u {
        // P4-503: Smoothstep atmospheric horizon fog to hide the LOD transition seam.
        let fs = f * f * (3.0 - 2.0 * f);
        let fog_tint = mix(globals.fog_color.rgb, globals.sky_color.rgb, 0.24);
        return vec4(mix(color.rgb, fog_tint, clamp(fs * globals.fog_color.a, 0.0, 1.0)), color.a);
    }
    return vec4(mix(color.rgb, globals.fog_color.rgb, f * globals.fog_color.a), color.a);
}
// P4-503: Lightweight color-grade boost (<0.1ms on Mali-G52 / Adreno 610, zero pow()).
fn freedom_polish_grade(rgb: vec3<f32>) -> vec3<f32> {
    let polish = globals.emissive_count.z;
    if (polish & 4u) == 0u {
        return rgb;
    }
    let lum = dot(rgb, vec3(0.2126, 0.7152, 0.0722));
    let sat = max(mix(vec3(lum), rgb, 1.10), vec3(0.0));
    let warm = sat * vec3(1.03, 1.01, 0.985);
    return warm / (vec3(1.0) + warm * 0.06);
}
// hdr.wgsl's brightness: the mean of luminance and the brightest channel, in
// linear light.
fn brightness(c: vec3<f32>) -> f32 {
    let l = pow(max(c, vec3(0.0)), vec3(2.2));
    return 0.5 * (dot(l, vec3(0.2126, 0.7152, 0.0722)) + max(l.r, max(l.g, l.b)));
}
@fragment fn fs_solid(in: TerrainOut) -> @location(0) vec4<f32> {
    return solid_color(in);
}
// The water mirror (gfx.rs's reflection pass): what lies below the water plane
// (`fog_ends.w`, camera-relative) would show above it in the mirror, so it is cut away.
@fragment fn fs_solid_mirror(in: TerrainOut) -> @location(0) vec4<f32> {
    if in.height < globals.fog_ends.w { discard; }
    return solid_color(in);
}
// Identical alpha cutout, HDR and fog for sections with fade_code == 0.
// Selecting this entrypoint is a CPU-side proof, never a quality option.
@fragment fn fs_cutout_static(in: TerrainOut) -> @location(0) vec4<f32> {
    let texel = sprite(in.uv, in.layer & 0x7fffu);
    if texel.a * in.color.a < 0.5 && (in.layer & 0x8000u) == 0u { discard; }
    var color = texel * in.color;
    if !TERRAIN_FULLY_VISIBLE {
        color = mix(globals.fog_color * vec4(1.0, 1.0, 1.0, color.a), color, in.visibility);
    }
    return solid_finish(in, texel, color);
}
fn solid_color(in: TerrainOut) -> vec4<f32> {
    // Sample before the per-pixel Bayer discard so textureSample stays in
    // uniform control flow on Mali / Adreno drivers.
    // Bit 15 of the layer marks opaque leaves (forceOpaque): no alpha cutout.
    let texel = sprite(in.uv, in.layer & 0x7fffu);
    if faded(in.fade, in.local, in.clip.xy) { discard; }
    if texel.a * in.color.a < 0.5 && (in.layer & 0x8000u) == 0u { discard; }
    var color = texel * in.color;
    // terrain.fsh: the fade-in mixes toward the fog colour.
    color = mix(globals.fog_color * vec4(1.0, 1.0, 1.0, color.a), color, in.visibility);
    return solid_finish(in, texel, color);
}
// The non-discarding path is used only for proven opaque, non-dithered quads.
@fragment fn fs_opaque(in: TerrainOut) -> @location(0) vec4<f32> {
    let texel = sprite(in.uv, in.layer & 0x7fffu);
    var color = texel * in.color;
    if !TERRAIN_FULLY_VISIBLE {
        color = mix(globals.fog_color * vec4(1.0, 1.0, 1.0, color.a), color, in.visibility);
    }
    return solid_finish(in, texel, color);
}
fn solid_finish(in: TerrainOut, texel: vec4<f32>, color: vec4<f32>) -> vec4<f32> {
    // Below 0.75, alpha tells HDR output (hdr.wgsl) a light source's pixel may
    // shine, and at which tier (mesher::hdr_tier): 0.525 at the lowest, 0 at the
    // brightest. Only pixels as bright as their sprite's threshold may: its
    // bright parts, or all of it. Nothing else reads the frame's alpha.
    var emissive = 1.0;
    if in.emission > 0u && globals.filtering.w > 0.0 {
        let whole = in.emission > 4u;
        let tier = select(in.emission, in.emission - 4u, whole);
        let l = in.layer & 0x7fffu;
        let t = textureLoad(emission_thresholds, vec2(i32(l % SPRITE_SPLIT), i32(l / SPRITE_SPLIT)), 0);
        if brightness(texel.rgb) >= select(t.r, t.g, whole) {
            emissive = 0.7 * f32(4u - min(tier, 4u)) / 4.0;
        }
    }
    if in.emissive_layer != 0xffffffffu {
        let mask = sprite(in.uv, in.emissive_layer);
        return apply_fog(vec4(freedom_polish_grade(mix(color.rgb, mask.rgb, mask.a)), mix(emissive, 0.1, mask.a)), in.spherical, in.cylindrical);
    }
    return apply_fog(vec4(freedom_polish_grade(color.rgb), emissive), in.spherical, in.cylindrical);
}
// Water, glass and other see-through faces draw whole as they fade in, the
// layer drawn first in front (gfx.rs's water tiers): dithered, the faded-out
// pixels showed the layer behind through the one in front, twice the water.
@fragment fn fs_translucent(in: TerrainOut) -> @location(0) vec4<f32> {
    let texel = sprite(in.uv, in.layer & 0x7fffu);
    var color = texel * in.color;
    color = mix(globals.fog_color * vec4(1.0, 1.0, 1.0, color.a), color, in.visibility);
    if color.a < 0.01 { discard; }
    let polish = globals.emissive_count.z;
    if (polish & 2u) != 0u && texel.b >= texel.r * 0.90 && color.a < 0.95 {
        // P4-503: Cheap crossing triangle-wave water shimmer (zero pow()/sin()/cos()).
        let tick = globals.time.x * 24000.0;
        let wa = fract(in.local.x * 0.42 + in.local.z * 0.25 + tick * 0.045);
        let wb = fract(in.local.z * 0.48 - in.local.x * 0.18 - tick * 0.033);
        let ta = 1.0 - abs(wa * 2.0 - 1.0);
        let tb = 1.0 - abs(wb * 2.0 - 1.0);
        let spec = ta * tb * 0.085;
        let sky_mix = mix(globals.fog_color.rgb, globals.sky_color.rgb, 0.65);
        color = vec4(mix(color.rgb, sky_mix, 0.10) + vec3(0.95, 0.98, 1.05) * spec, color.a);
    }
    return apply_fog(vec4(freedom_polish_grade(color.rgb), color.a), in.spherical, in.cylindrical);
}

