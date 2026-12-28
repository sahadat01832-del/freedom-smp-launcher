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
fn sprite_grad(uv: vec2<f32>, layer: u32, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
    let l = i32(layer % SPRITE_SPLIT);
    if SPRITE_ARRAYS == 1u {
        return textureSampleGrad(sprites, sprite_sampler, uv, l, dx, dy);
    }
    switch layer / SPRITE_SPLIT {
        case 0u: { return textureSampleGrad(sprites, sprite_sampler, uv, l, dx, dy); }
        case 1u: { return textureSampleGrad(sprites_1, sprite_sampler, uv, l, dx, dy); }
        case 2u: { return textureSampleGrad(sprites_2, sprite_sampler, uv, l, dx, dy); }
        case 3u: { return textureSampleGrad(sprites_3, sprite_sampler, uv, l, dx, dy); }
        case 4u: { return textureSampleGrad(sprites_4, sprite_sampler, uv, l, dx, dy); }
        case 5u: { return textureSampleGrad(sprites_5, sprite_sampler, uv, l, dx, dy); }
        case 6u: { return textureSampleGrad(sprites_6, sprite_sampler, uv, l, dx, dy); }
        default: { return textureSampleGrad(sprites_7, sprite_sampler, uv, l, dx, dy); }
    }
}
// The same at an explicit mip level.
fn sprite_level(uv: vec2<f32>, layer: u32, lod: f32) -> vec4<f32> {
    let l = i32(layer % SPRITE_SPLIT);
    if SPRITE_ARRAYS == 1u {
        return textureSampleLevel(sprites, sprite_sampler, uv, l, lod);
    }
    switch layer / SPRITE_SPLIT {
        case 0u: { return textureSampleLevel(sprites, sprite_sampler, uv, l, lod); }
        case 1u: { return textureSampleLevel(sprites_1, sprite_sampler, uv, l, lod); }
        case 2u: { return textureSampleLevel(sprites_2, sprite_sampler, uv, l, lod); }
        case 3u: { return textureSampleLevel(sprites_3, sprite_sampler, uv, l, lod); }
        case 4u: { return textureSampleLevel(sprites_4, sprite_sampler, uv, l, lod); }
        case 5u: { return textureSampleLevel(sprites_5, sprite_sampler, uv, l, lod); }
        case 6u: { return textureSampleLevel(sprites_6, sprite_sampler, uv, l, lod); }
        default: { return textureSampleLevel(sprites_7, sprite_sampler, uv, l, lod); }
    }
}
// texture_sampling.glsl's sampleNearest: the sprite's texels stay square pixels, blending only
// across the one screen pixel where two meet, so a linear (and anisotropic) sampler keeps them crisp.
fn sample_nearest(uv: vec2<f32>, layer: u32, pixel: vec2<f32>, du: vec2<f32>, dv: vec2<f32>,
                  texel_screen: vec2<f32>) -> vec4<f32> {
    let texel_coords = uv * globals.filtering.y;
    let center = round(texel_coords) - 0.5;
    var offset = texel_coords - center;
    if TERRAIN_FILTERING == 0u {
        offset = (offset - 0.5) * (pixel * inverseSqrt(max(du * du + dv * dv, vec2(1e-24)))) + 0.5;
    } else {
        offset = (offset - 0.5) * pixel / max(texel_screen, vec2(1e-12)) + 0.5;
    }
    offset = clamp(offset, vec2(0.0), vec2(1.0));
    let du_safe = clamp(du, vec2(-0.5), vec2(0.5));
    let dv_safe = clamp(dv, vec2(-0.5), vec2(0.5));
    return sprite_grad((center + offset) * pixel, layer, du_safe, dv_safe);
}
// sampleRGSS: four rotated-grid samples of the two nearest mip levels, faded in as the texels
// shrink below two screen pixels, over sample_nearest.
fn sample_rgss(uv: vec2<f32>, layer: u32, pixel: vec2<f32>, du: vec2<f32>, dv: vec2<f32>,
               texel_screen: vec2<f32>) -> vec4<f32> {
    let max_texel = max(texel_screen.x, texel_screen.y);
    let min_pixel = min(pixel.x, pixel.y);
    let blend = smoothstep(min_pixel, min_pixel * 2.0, max_texel);
    let du_len = length(du);
    let dv_len = length(dv);
    let effective = sqrt(min(du_len, dv_len) * max(du_len, dv_len));
    let exact = max(0.0, log2(effective / min_pixel));
    let low = floor(exact);
    let mip_blend = fract(exact);
    var offsets = array<vec2<f32>, 4>(
        vec2(0.125, 0.375), vec2(-0.125, -0.375), vec2(0.375, -0.125), vec2(-0.375, 0.125));
    var sum_low = vec4(0.0);
    var sum_high = vec4(0.0);
    for (var i = 0; i < 4; i++) {
        let p = uv + offsets[i] * pixel;
        sum_low += sprite_level(p, layer, low);
        sum_high += sprite_level(p, layer, low + 1.0);
    }
    let rgss = mix(sum_low * 0.25, sum_high * 0.25, mip_blend);
    return mix(sample_nearest(uv, layer, pixel, du, dv, texel_screen), rgss, blend);
}
// Distant terrain tiles (lod/mesh.rs) count their UVs in blocks past 1: each block takes the
// sprite again, as separate faces would under the clamped sampler. Sprite UVs in [0, 1] stay.
fn tile_uv(uv: vec2<f32>) -> vec2<f32> {
    return uv - max(ceil(uv) - 1.0, vec2(0.0));
}
fn sprite(tiled: vec2<f32>, layer: u32) -> vec4<f32> {
    // terrain.fsh's two sampling paths: sampleRGSS for RGSS, sampleNearest otherwise.
    // The gradients come from the unwrapped UV, so the mip level holds across block seams.
    let du = dpdx(tiled);
    let dv = dpdy(tiled);
    let uv = tile_uv(tiled);
    let pixel = vec2(1.0 / globals.filtering.y);
    if TERRAIN_FILTERING == 0u {
        return sample_nearest(uv, layer, pixel, du, dv, vec2(0.0));
    }
    let texel_screen = sqrt(du * du + dv * dv);
    if TERRAIN_FILTERING == 1u || (TERRAIN_FILTERING == 3u && u32(globals.filtering.x) == 1u) {
        return sample_rgss(uv, layer, pixel, du, dv, texel_screen);
    }
    return sample_nearest(uv, layer, pixel, du, dv, texel_screen);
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
    @location(11) world_pos: vec3<f32>,
    @location(12) light_uv: vec2<f32>,
}
// Whether a fading tile or section leaves this pixel out (gfx/lod.rs's
// `fade_code`, `fade_out_code`). It fades in, or out, chunk by chunk: each
// column of its own grid (`local`, the tile-relative position: 16 blocks,
// 2^level for coarse tiles) starts in turn over the first half of the fade
// and fades over the second, as a 4x4 ordered pattern in the face's plane,
// its unit the power of two of a block nearest 1.5 pixels, so it stays on
// the terrain as the camera moves. `dx` and `dy`: `local`'s screen
// derivatives.
fn faded(code: u32, local: vec3<f32>, dx: vec3<f32>, dy: vec3<f32>) -> bool {
    if code == 0u { return false; }
    // Sixty-fourths of the fade: 1 to 63 fading in, 65 to 128 fading out.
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
    let n = abs(cross(dx, dy));
    var plane = local.xy;
    if n.x >= n.y && n.x >= n.z {
        plane = local.yz;
    } else if n.y >= n.z {
        plane = local.xz;
    }
    let pixel = max(length(dx), length(dy));
    let unit = exp2(ceil(log2(max(pixel * 1.5, 1.0 / 16.0))));
    let p = vec2<u32>(bitcast<vec2<u32>>(vec2<i32>(floor(plane / unit)))) & vec2(3u);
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
// P4-401 packed terrain vertex decode (12 bytes, three u32 words).
// Layout matches mesher/packed.rs: word0 = x,y,z 10 bits at 1/16 block with
// +8 bias; word1 = u,v 12 bits (section 1/2048 unit, tiled 1/32 block) and
// tint palette index in bits 24..32; word2 = layer 14 bits, opaque bit 14,
// sky light / 4 in bits 15..21, block light / 4 in bits 21..27.
struct PackedTerrainVertex {
    pos: vec3<f32>,
    uv: vec2<f32>,
    layer: u32,
    light: vec2<u32>,
    tint_index: u32,
};
fn decode_packed_terrain_vertex(w0: u32, w1: u32, w2: u32, tiled: bool) -> PackedTerrainVertex {
    let x = f32(w0 & 0x3FFu) / 16.0 - 8.0;
    let y = f32((w0 >> 10u) & 0x3FFu) / 16.0 - 8.0;
    let z = f32((w0 >> 20u) & 0x3FFu) / 16.0 - 8.0;
    let u_raw = f32(w1 & 0xFFFu);
    let v_raw = f32((w1 >> 12u) & 0xFFFu);
    let uv = select(vec2<f32>(u_raw, v_raw) / 2048.0,
        vec2<f32>(u_raw, v_raw) / 32.0, tiled);
    let layer = (w2 & 0x3FFFu) | (((w2 >> 14u) & 1u) << 15u);
    let sky = ((w2 >> 15u) & 0x3Fu) * 4u;
    let block = ((w2 >> 21u) & 0x3Fu) * 4u;
    var decoded: PackedTerrainVertex;
    decoded.pos = vec3<f32>(x, y, z);
    decoded.uv = uv;
    decoded.layer = layer;
    decoded.light = vec2<u32>(sky, block);
    decoded.tint_index = (w1 >> 24u) & 0xFFu;
    return decoded;
}
fn terrain_uv(packed: vec2<u32>, w: f32, color: vec4<f32>) -> vec2<f32> {
    // P4-402 greedy merged quads mark their alpha high nibble with 14 (224..=239 -> ~0.878..0.937)
    // and store block UVs at 32 steps per block. Branchless select separates fluid 223/255 (0.8745)
    // and opaque 240/255 (0.9412) / 255/255 (1.0) with zero round() overhead.
    let step = select(instance_step(w), 1.0 / 32.0, color.a > 0.876 && color.a < 0.9395);
    return vec2<f32>(packed) * step;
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
// Flat section draws (gfx/flat.rs): one draw per arena page over the frame's
// index list. A section's vertices fill whole 256-vertex blocks of its page:
// the block gives its resident slot, the slot its camera-relative origin.
@group(1) @binding(0) var<storage, read> block_slots: array<u32>;
@group(1) @binding(1) var<storage, read> slot_origins: array<vec4<f32>>;
@vertex fn vs_terrain_flat(
    @builtin(vertex_index) vertex: u32,
    @location(0) position: vec3<f32>, @location(1) uv: vec2<u32>,
    @location(2) layer: u32, @location(3) color: vec4<f32>, @location(4) light: vec2<u32>
) -> TerrainOut {
    let origin = slot_origins[block_slots[vertex >> 8u]];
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
@vertex fn vs_terrain_flat_opaque(
    @builtin(vertex_index) vertex: u32,
    @location(0) position: vec3<f32>, @location(1) uv: vec2<u32>,
    @location(2) layer: u32, @location(3) color: vec4<f32>, @location(4) light: vec2<u32>
) -> TerrainOut {
    let origin = slot_origins[block_slots[vertex >> 8u]];
    if !opaque_quad(layer, origin.w) { return left_out(); }
    return terrain_vertex(position, terrain_uv(uv, origin.w, color), layer, color, light, origin.xyz,
        origin.w);
}
@vertex fn vs_terrain_flat_cutout(
    @builtin(vertex_index) vertex: u32,
    @location(0) position: vec3<f32>, @location(1) uv: vec2<u32>,
    @location(2) layer: u32, @location(3) color: vec4<f32>, @location(4) light: vec2<u32>
) -> TerrainOut {
    let origin = slot_origins[block_slots[vertex >> 8u]];
    if opaque_quad(layer, origin.w) { return left_out(); }
    return terrain_vertex(position, terrain_uv(uv, origin.w, color), layer, color, light, origin.xyz,
        origin.w);
}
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
    out.world_pos = pos;
    out.light_uv = vec2(clamp(f32(light.x) / 15.0, 0.0, 1.0), clamp(block / 15.0, 0.0, 1.0));
    out.spherical = length(pos);
    out.cylindrical = max(length(pos.xz), abs(pos.y));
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
    return vec4(mix(color.rgb, globals.fog_color.rgb, f * globals.fog_color.a), color.a);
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
    let dx = dpdx(in.local);
    let dy = dpdy(in.local);
    if faded(in.fade, in.local, dx, dy) { discard; }
    // Bit 15 of the layer marks opaque leaves (forceOpaque): no alpha cutout.
    let texel = sprite(in.uv, in.layer & 0x7fffu);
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
// ===== Freedom SMP Ultra-Lean Single-Pass Mobile Shaders (ZERO pow/sin/cos/sky-grad per terrain pixel) =====
fn freedom_aces(x: vec3<f32>) -> vec3<f32> {
    return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), vec3(0.0), vec3(1.0));
}

fn freedom_apply_aerial_fog(rgb: vec3<f32>, in: TerrainOut, style: u32) -> vec3<f32> {
    let polish = globals.emissive_count.z;
    let cyl = select(in.cylindrical, max(length(in.world_pos.xz), abs(in.world_pos.y) * 0.45), (polish & 1u) != 0u);
    let f = max(linear_fog(in.spherical, globals.fog.x, globals.fog.y),
                linear_fog(cyl, globals.fog.z, globals.fog.w));
    if (polish & 1u) == 0u {
        return mix(rgb, globals.fog_color.rgb, clamp(f * globals.fog_color.a, 0.0, 1.0));
    }
    // Smoothstep-shaped aerial perspective (one multiply chain, no pow):
    // near terrain stays clear, distance melts in progressively.
    let fs = f * f * (3.0 - 2.0 * f);
    if fs <= 0.001 { return rgb; }
    let fog_tint = mix(globals.fog_color.rgb, globals.sky_color.rgb, select(0.28, 0.48, style == 2u));
    // Horizon band: a fragment seen looking nearly level (its direction to
    // the camera is near-horizontal) fades toward sky colour instead of fog
    // colour, so the ground meets the sky with no hard line. Squared, so the
    // band is soft and only widens the tint where fog is already present.
    let to_cam = select(vec3(0.0, 1.0, 0.0), normalize(-in.world_pos),
        dot(in.world_pos, in.world_pos) > 1e-8);
    let horizon = clamp(1.0 - abs(to_cam.y) * 2.8, 0.0, 1.0);
    let horizon_sq = horizon * horizon;
    // The warm horizon tint stays on the sun's side: compare the horizontal
    // camera-to-fragment azimuth with the sun azimuth, squared to keep it
    // concentrated near the sun without a hard edge.
    let sun_dir = globals.sun.xyz;
    let fwd_xz = -to_cam.xz;
    let sun_face = clamp(dot(fwd_xz, sun_dir.xz)
        / (max(length(fwd_xz), 1e-4) * max(length(sun_dir.xz), 1e-4)) * 0.5 + 0.5, 0.0, 1.0);
    let sun_face_sq = sun_face * sun_face;
    let sunset_amt = clamp(globals.sunrise.a, 0.0, 1.0)
        * clamp(1.0 - abs(sun_dir.y) * 3.8, 0.0, 1.0);
    let horizon_tint0 = mix(globals.fog_color.rgb, globals.sky_color.rgb,
        select(select(0.42, 0.58, style == 2u), 0.46, style == 3u));
    let horizon_tint = mix(horizon_tint0, globals.sunrise.rgb,
        clamp(sunset_amt * sun_face_sq * 1.4, 0.0, 0.75));
    let tint = mix(fog_tint, horizon_tint, horizon_sq * 0.70);
    return mix(rgb, tint, clamp(fs * globals.fog_color.a, 0.0, 1.0));
}

// Per-pixel warm glow from the nearest dynamic lights (dynamic_light.rs:
// camera-relative positions in globals.dynamic_lights, level in w, count in
// time.z). Style paths only, and skipped wholesale when no light is set or
// the fragment is far from the camera, where the glow is invisible
// under fog anyway. Bounded to the 8 lights nearest the camera (the list is sorted
// that way when built) and to squared-distance tests, taking one sqrt only
// for a light whose radius actually reaches this fragment.
fn freedom_dynamic_glow(pos: vec3<f32>, dist: f32) -> f32 {
    let count = min(u32(globals.time.z), 8u);
    if count == 0u || dist > 64.0 { return 0.0; }
    var lvl = 0.0;
    for (var i = 0u; i < count; i++) {
        let l = globals.dynamic_lights[i];
        let delta = pos - l.xyz;
        let d2 = dot(delta, delta);
        let r = max(l.w, 0.0);
        if d2 <= r * r {
            lvl = max(lvl, r - sqrt(d2));
        }
    }
    return clamp(lvl / 15.0, 0.0, 1.0);
}

fn freedom_shade_terrain(in: TerrainOut, texel: vec4<f32>, base_rgb: vec3<f32>, style: u32) -> vec3<f32> {
    let raw_n = cross(dpdx(in.world_pos), dpdy(in.world_pos));
    let n = select(vec3(0.0, 1.0, 0.0), normalize(raw_n), dot(raw_n, raw_n) > 1e-10);
    let sun_dir = globals.sun.xyz;
    let light_dir = select(-sun_dir, sun_dir, sun_dir.y >= -0.05);

    let wdot = dot(n, light_dir);
    let ndotl = max(wdot, 0.0);
    let sun_vis = clamp((in.light_uv.x - 0.55) * 2.5, 0.0, 1.0);
    // Wrapped diffuse: a cheap softened terminator (no pow) so faces just
    // past the light line keep a little warm wrap instead of snapping to
    // flat shadow. Strongest in the soft style, weakest in the vibrant one.
    let wrapped = clamp((wdot + 0.45) * 0.68965517, 0.0, 1.0);
    let wrap_amt = select(select(0.30, 0.55, style == 2u), 0.20, style == 3u);
    let direct = mix(ndotl, wrapped, wrap_amt) * sun_vis;

    // Style 1: Complementary Clean | Style 2: BSL Soft | Style 3: Sildur's Vibrant
    let sun_c = select(select(vec3(1.16, 1.12, 1.03), vec3(1.13, 1.06, 0.95), style == 2u), vec3(1.24, 1.13, 0.94), style == 3u);
    let shd_c = select(select(vec3(0.74, 0.82, 0.97), vec3(0.84, 0.88, 0.98), style == 2u), vec3(0.62, 0.72, 0.94), style == 3u);
    let torch_c = select(select(vec3(1.18, 0.78, 0.36), vec3(1.12, 0.82, 0.46), style == 2u), vec3(1.34, 0.68, 0.22), style == 3u);

    var rgb = base_rgb * mix(shd_c, sun_c, direct * 0.80 + 0.12 * sun_vis);
    // Ambient gradient, shade side only (sunlit faces stay clean): up faces
    // take a cooler sky ambient, down faces a warm ground bounce, and
    // terrain well above/below the camera eases lighter/darker by height.
    // world_pos is camera-relative, so this is a gentle on-screen gradient,
    // not absolute world height.
    let up_amb = clamp(n.y * 0.5 + 0.5, 0.0, 1.0);
    let amb_tint = mix(vec3(1.07, 0.93, 0.75), vec3(0.89, 0.97, 1.11), up_amb);
    let amb_amt = select(select(0.30, 0.38, style == 2u), 0.24, style == 3u);
    rgb = rgb * mix(vec3(1.0), amb_tint, (1.0 - direct) * amb_amt);
    let h_grad = clamp(in.world_pos.y * 0.005, -0.22, 0.30);
    rgb = rgb * (1.0 + h_grad * select(select(0.35, 0.25, style == 2u), 0.45, style == 3u)
        * (0.35 + 0.65 * sun_vis));
    // Warm golden torchlight (block_l * block_l, includes handheld dynamic light)
    let b2 = in.light_uv.y * in.light_uv.y;
    rgb += texel.rgb * torch_c * b2 * select(0.42, 0.54, style == 3u);
    // Sharper per-pixel warm halo around the nearest dynamic lights than the
    // per-vertex block light above can give, with a faint whole-light flicker
    // (one shared triangle wave of game time: no per-pixel spatial noise).
    // Emissive pixels (ores, lava, glow blocks) catch extra of it.
    let glow_lvl = freedom_dynamic_glow(in.world_pos, in.spherical);
    let flick_tri = 1.0 - abs(fract(globals.time.x * 24000.0 * 0.045) * 2.0 - 1.0);
    let glow2 = glow_lvl * glow_lvl * (0.94 + 0.06 * flick_tri);
    let emis_boost = select(1.0, 1.55, in.emission > 0u);
    rgb += texel.rgb * torch_c * glow2
        * select(select(0.26, 0.20, style == 2u), 0.36, style == 3u) * emis_boost;

    // Subtle ore / emissive pop in dim areas, warmer near a dynamic light
    let cmax = max(texel.r, max(texel.g, texel.b));
    let cmin = min(texel.r, min(texel.g, texel.b));
    let ore_pop = select(0.0, 0.34, (in.emission > 0u) || ((in.light_uv.x < 0.78) && ((cmax - cmin) > 0.30) && (cmax > 0.44)));
    rgb += texel.rgb * ore_pop * (1.0 + glow2 * 0.8);

    // Style contrast / saturation / ACES tone curve (modulated by P4-503 grade toggle).
    if (globals.emissive_count.z & 4u) != 0u {
        let lum = dot(rgb, vec3(0.2126, 0.7152, 0.0722));
        let sat = select(select(1.12, 1.06, style == 2u), 1.26, style == 3u);
        rgb = max(mix(vec3(lum), rgb, sat), vec3(0.0));
        if style == 2u {
            rgb = mix(rgb, freedom_aces(rgb * 1.10), 0.55);
        } else {
            rgb = rgb / (vec3(1.0) + rgb * 0.12);
        }
    }
    return freedom_apply_aerial_fog(clamp(rgb, vec3(0.0), vec3(1.0)), in, style);
}

fn freedom_shade_water(in: TerrainOut, texel: vec4<f32>, base_color: vec4<f32>, style: u32) -> vec4<f32> {
    let is_water = (texel.b >= texel.r * 0.90) && (base_color.a < 0.95);
    if !is_water {
        return vec4(freedom_shade_terrain(in, texel, base_color.rgb, style), base_color.a);
    }
    let raw_n = cross(dpdx(in.world_pos), dpdy(in.world_pos));
    var n = select(vec3(0.0, 1.0, 0.0), normalize(raw_n), dot(raw_n, raw_n) > 1e-10);
    let view_dir = select(vec3(0.0, 1.0, 0.0), normalize(-in.world_pos),
        dot(in.world_pos, in.world_pos) > 1e-8);
    // Animated ripple normal: two cheap crossing triangle waves (fract
    // sawtooths folded by abs, so still no trig and no pow) travel over the
    // surface and bend the fresnel/specular below into moving shimmer.
    // time.x is the bounded ((game time % 24000) + partial)/24000, so the
    // phase stays precise however long the session runs; world_pos is
    // camera-relative, which is fine at this subtle amplitude. Side faces
    // keep most of their flat normal via up_f.
    let tick = globals.time.x * 24000.0;
    let wave_a = fract(in.world_pos.x * 0.45 + in.world_pos.z * 0.28 + tick * 0.050);
    let wave_b = fract(in.world_pos.z * 0.52 - in.world_pos.x * 0.19 - tick * 0.037);
    let tri_a = 1.0 - abs(wave_a * 2.0 - 1.0);
    let tri_b = 1.0 - abs(wave_b * 2.0 - 1.0);
    let ripple_amt = select(
        0.0,
        select(select(0.055, 0.035, style == 2u), 0.085, style == 3u),
        (globals.emissive_count.z & 2u) != 0u
    );
    let up_f = clamp(n.y * 0.5 + 0.5, 0.0, 1.0);
    n = normalize(n + vec3(tri_a - 0.5, 0.0, tri_b - 0.5) * (ripple_amt * (0.35 + 0.65 * up_f)));
    // Cheap quadratic Fresnel (ZERO pow(), ZERO sin/cos, ZERO sky_gradient)
    let f = 1.0 - max(dot(n, view_dir), 0.0);
    let fresnel = clamp(0.08 + 0.85 * f * f, 0.08, 0.90);

    let sky_refl = mix(globals.fog_color.rgb, globals.sky_color.rgb, 0.65);
    let water_tint = select(select(vec3(0.15, 0.55, 0.66), vec3(0.22, 0.52, 0.60), style == 2u), vec3(0.10, 0.50, 0.82), style == 3u);
    let body = mix(base_color.rgb, water_tint * (0.65 + 0.42 * in.light_uv.x), 0.52);

    // Fast squaring specular highlight (ZERO pow())
    let sun_dir = globals.sun.xyz;
    let light_dir = select(-sun_dir, sun_dir, sun_dir.y >= -0.05);
    let h = normalize(light_dir + view_dir);
    let s = max(dot(n, h), 0.0);
    let s2 = s * s;
    let s4 = s2 * s2;
    let s8 = s4 * s4;
    // Where the two ripple bands cross, the highlight sparkles a little
    // brighter as they travel; kept to a modest swing around the base spec.
    let shimmer = select(1.0, 0.82 + 0.36 * tri_a * tri_b, (globals.emissive_count.z & 2u) != 0u);
    let spec = s8 * s8 * in.light_uv.x * shimmer;

    let final_rgb = freedom_apply_aerial_fog(
        clamp(mix(body, sky_refl, fresnel * 0.72) + vec3(1.10, 1.04, 0.90) * spec, vec3(0.0), vec3(1.0)),
        in,
        style,
    );
    return vec4(final_rgb, clamp(mix(base_color.a, 0.90, fresnel * 0.60), 0.54, 0.95));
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
    let style = globals.emissive_count.y;
    if style > 0u {
        var shaded = freedom_shade_terrain(in, texel, color.rgb, style);
        if in.emissive_layer != 0xffffffffu {
            let mask = sprite(in.uv, in.emissive_layer);
            shaded = mix(shaded, mask.rgb * 1.15, mask.a);
            emissive = mix(emissive, 0.1, mask.a);
        }
        return vec4(shaded, emissive);
    }
    if in.emissive_layer != 0xffffffffu {
        let mask = sprite(in.uv, in.emissive_layer);
        return apply_fog(vec4(mix(color.rgb, mask.rgb, mask.a), mix(emissive, 0.1, mask.a)), in.spherical, in.cylindrical);
    }
    return apply_fog(vec4(color.rgb, emissive), in.spherical, in.cylindrical);
}
// Water, glass and other see-through faces draw whole as they fade in, the
// layer drawn first in front (gfx.rs's water tiers): dithered, the faded-out
// pixels showed the layer behind through the one in front, twice the water.
@fragment fn fs_translucent(in: TerrainOut) -> @location(0) vec4<f32> {
    let texel = sprite(in.uv, in.layer & 0x7fffu);
    var color = texel * in.color;
    color = mix(globals.fog_color * vec4(1.0, 1.0, 1.0, color.a), color, in.visibility);
    if color.a < 0.01 { discard; }
    let style = globals.emissive_count.y;
    if style > 0u {
        return freedom_shade_water(in, texel, color, style);
    }
    return apply_fog(color, in.spherical, in.cylindrical);
}

// Sky (SkyRenderer): the 10-vertex sky disc fan at y = 16 (radius 512) in
// the sky colour with sky fog (sky.fsh: fog 0..FogSkyEnd on the spherical
// distance, a step at FogSkyEnd on the cylindrical one), evaluated per pixel
// along the view ray with the fan's interpolated vertex distances; the
// clear colour (fog colour) elsewhere; the sunrise/sunset fan blended over
// it; the dark disc (y = -4) below the horizon when the camera is low.
struct SkyOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) ndc: vec2<f32>,
}
@vertex fn vs_sky(@builtin(vertex_index) i: u32) -> SkyOut {
    let p = vec2(f32(i32(i & 1u) * 4 - 1), f32(i32(i >> 1u) * 4 - 1));
    var out: SkyOut;
    out.clip = vec4(p, 0.0, 1.0);
    out.ndc = p;
    return out;
}
fn view_ray(ndc: vec2<f32>) -> vec3<f32> {
    return normalize((globals.inverse_view * vec4(ndc.x * globals.misc.z * globals.misc.w,
        ndc.y * globals.misc.w, -1.0, 0.0)).xyz);
}
const PI: f32 = 3.14159265;
// Interpolated (spherical, cylindrical) distance where the ray meets a disc
// fan at height y, or negative when it misses.
fn disc_distance(d: vec3<f32>, y: f32) -> vec2<f32> {
    if d.y * y <= 0.0 { return vec2(-1.0); }
    let p = d * (y / d.y);
    let h = length(p.xz);
    let phi = atan2(p.z, p.x);
    let sector = PI / 4.0;
    let delta = phi - (floor(phi / sector) * sector + sector * 0.5);
    let edge = 512.0 * cos(sector * 0.5) / cos(delta);
    if h > edge { return vec2(-1.0); }
    let s = h / edge;
    let ay = abs(y);
    let rim = sqrt(512.0 * 512.0 + y * y);
    return vec2(ay + s * (rim - ay), ay + s * (512.0 - ay));
}
fn sky_fog(color: vec3<f32>, dist: vec2<f32>) -> vec3<f32> {
    let end = globals.fog_ends.x;
    let f = max(linear_fog(dist.x, 0.0, end), linear_fog(dist.y, end, end));
    return mix(color, globals.fog_color.rgb, f * globals.fog_color.a);
}
// Weight of the fan centre where the ray crosses the sunrise fan (0 when missed):
// Moller-Trumbore from the origin along d, over normals built once a frame
// (gfx/sunrise_fan.rs). The barycentrics are apex/s, k1/s and -k0/s; s is -det.
fn sunrise_weight_full(d: vec3<f32>) -> f32 {
    if globals.sunrise.a <= 0.001 { return 0.0; }
    var best = 0.0;
    var k0 = dot(d, globals.sunrise_fan[16].xyz);
    for (var i = 0; i < 16; i++) {
        let triangle = globals.sunrise_fan[i];
        let k1 = dot(d, globals.sunrise_fan[16 + (i + 1) % 16].xyz);
        // A hit needs s on the side of w, so k0 and k1 on either side of 0.
        if k0 * triangle.w <= 0.0 && k1 * triangle.w >= 0.0 {
            let apex = dot(d, triangle.xyz);
            let s = apex + k1 - k0;
            if abs(s) >= 1e-6 && s * triangle.w > 0.0 && apex * s >= 0.0 && k1 * s >= 0.0
                && k0 * s <= 0.0 {
                best = max(best, apex / s);
            }
        }
        k0 = k1;
    }
    return best;
}
// The rim's YZ projection is an ellipse. Comparing its unsquashed X/Y
// magnitudes with tan(PI/8) selects one of sixteen sectors without atan2.
fn sunrise_triangle_weight(d: vec3<f32>, i: u32) -> f32 {
    let k0 = dot(d, globals.sunrise_fan[16u+i].xyz);
    let k1 = dot(d, globals.sunrise_fan[16u+(i+1u)%16u].xyz);
    let triangle = globals.sunrise_fan[i];
    let apex = dot(d, triangle.xyz);
    let s = apex + k1 - k0;
    if abs(s) >= 1e-6 && s * triangle.w > 0.0 && apex * s >= 0.0
        && k1 * s >= 0.0 && k0 * s <= 0.0 {
        return apex / s;
    }
    return 0.0;
}
fn sunrise_weight(d: vec3<f32>) -> f32 {
    if globals.sunrise.a <= 0.001 { return 0.0; }
    if dot(d.yz, d.yz) < 1e-10 { return sunrise_weight_full(d); }
    // The camera lies in the rim plane. A forward ray can reach the fan
    // only on the apex side. Keep a guard for rounded coplanar normals.
    let apex = dot(d, globals.sunrise_fan[0].xyz);
    if apex * globals.sunrise_fan[0].w < -1e-4 { return 0.0; }
    let y = dot(d, globals.sunrise_fan[16].xyz);
    let x = -dot(d, globals.sunrise_fan[20].xyz);
    let ax = abs(x);
    let ay = abs(y);
    let tangent = 0.414213562373095;
    let quadrant_sector = select(select(0u, 1u, ay > ax * tangent),
        select(2u, 3u, ax < ay * tangent), ay > ax);
    let sector = select(select(8u + quadrant_sector, 7u - quadrant_sector, y >= 0.0),
        select(15u - quadrant_sector, quadrant_sector, y >= 0.0), x >= 0.0);
    var best = max(sunrise_triangle_weight(d, sector),
        sunrise_triangle_weight(d, (sector + 8u) % 16u));
    // Test adjacent sectors only at a rounded boundary; their exact rim
    // normals remain the authority for hit tests and interpolation weights.
    let k0 = dot(d, globals.sunrise_fan[16u+sector].xyz);
    let k1 = dot(d, globals.sunrise_fan[16u+(sector+1u)%16u].xyz);
    if min(abs(k0), abs(k1)) < max(ax, ay) * 0.001 {
        best = max(best, sunrise_triangle_weight(d, (sector + 15u) % 16u));
        best = max(best, sunrise_triangle_weight(d, (sector + 1u) % 16u));
        best = max(best, sunrise_triangle_weight(d, (sector + 7u) % 16u));
        best = max(best, sunrise_triangle_weight(d, (sector + 9u) % 16u));
    }
    return best;
}
// The sky's colour along the view ray `d` (a shader pack's sky stage gets it as its input:
// gfx/native_sky.rs builds that stage from this section).
fn freedom_sky_gradient(d: vec3<f32>, style: u32) -> vec3<f32> {
    let sun_dir = select(vec3(0.0, 1.0, 0.0), normalize(globals.sun.xyz), dot(globals.sun.xyz, globals.sun.xyz) > 1e-8);
    let day_f = clamp(sun_dir.y * 2.6 + 0.32, 0.0, 1.0);
    let sunset_f = clamp(1.0 - abs(sun_dir.y) * 3.8, 0.0, 1.0) * smoothstep(-0.28, 0.08, sun_dir.y);
    let up = clamp(d.y, 0.0, 1.0);
    let h1 = 1.0 - up;
    let horiz = h1 * h1;
    // How much this ray's azimuth faces the sun (0 opposite, 1 toward it),
    // squared so warmth concentrates on the sun side of the horizon.
    let sun_face = clamp(dot(d.xz, sun_dir.xz)
        / (max(length(d.xz), 1e-4) * max(length(sun_dir.xz), 1e-4)) * 0.5 + 0.5, 0.0, 1.0);
    let sun_face_sq = sun_face * sun_face;

    var zenith_day = vec3(0.18, 0.48, 0.92);
    var horiz_day = vec3(0.68, 0.86, 0.99);
    var sunset_col = vec3(1.05, 0.54, 0.28);
    if style == 2u {
        zenith_day = vec3(0.30, 0.56, 0.90);
        horiz_day = vec3(0.84, 0.91, 0.98);
        sunset_col = vec3(1.06, 0.68, 0.44);
    } else if style == 3u {
        zenith_day = vec3(0.08, 0.34, 0.88);
        horiz_day = vec3(0.56, 0.82, 1.00);
        sunset_col = vec3(1.18, 0.46, 0.16);
    }
    let day_sky = mix(zenith_day, horiz_day, horiz);
    let night_sky = mix(vec3(0.025, 0.045, 0.11), vec3(0.07, 0.11, 0.21), horiz);
    var sky = mix(night_sky, day_sky, day_f);
    sky = mix(sky, globals.sky_color.rgb * 1.05, 0.18 + clamp(globals.misc.x, 0.0, 1.0) * 0.55);

    let sdot = max(dot(d, sun_dir), 0.0);
    let s2 = sdot * sdot;
    let s4 = s2 * s2;
    let mie = s4 * s4;
    let sun_disc = smoothstep(0.9968, 0.9994, sdot);
    let sun_col = mix(vec3(1.05, 0.95, 0.78), sunset_col, sunset_f);
    sky += sun_col * (mie * select(0.34, 0.52, style == 3u) + sun_disc * 0.95) * day_f;
    // Atmospheric horizon band: right at the horizon the sky dissolves into
    // the renderer's fog colour (squared falloff, so the line where ground
    // fog ends and sky begins disappears). Weaker at night, when the fog
    // colour is dark and the band should stay faint.
    let band = clamp(1.0 - abs(d.y) * 4.5, 0.0, 1.0);
    let band_sq = band * band;
    let band_amt = select(select(0.30, 0.22, style == 2u), 0.38, style == 3u);
    sky = mix(sky, globals.fog_color.rgb, band_sq * band_amt * (0.5 + 0.5 * day_f));
    // Sunset warmth at the horizon: a little scattered light all round, most
    // of it toward the sun's azimuth (sun_face_sq), on top of the fog band.
    sky = mix(sky, sunset_col, sunset_f * horiz * (0.16 + 0.62 * sun_face_sq));
    if d.y < 0.0 {
        let below = clamp(-d.y * 5.5556, 0.0, 1.0);
        sky = mix(sky, globals.fog_color.rgb, below * below * (3.0 - 2.0 * below));
    }
    return clamp(sky, vec3(0.0), vec3(1.0));
}

fn sky_along_ray(d: vec3<f32>) -> vec3<f32> {
    if globals.emissive_count.y > 0u {
        return freedom_sky_gradient(d, globals.emissive_count.y);
    }
    var color = globals.fog_color.rgb;
    let dist = disc_distance(d, 16.0);
    if dist.x >= 0.0 {
        color = sky_fog(globals.sky_color.rgb, dist);
    }
    let w = sunrise_weight(d);
    if w > 0.0 {
        color = mix(color, globals.sunrise.rgb, w * globals.sunrise.a);
    }
    return color;
}
@fragment fn fs_sky(in: SkyOut) -> @location(0) vec4<f32> {
    return vec4(sky_along_ray(view_ray(in.ndc)), 1.0);
}
@fragment fn fs_dark_disc(in: SkyOut) -> @location(0) vec4<f32> {
    let d = view_ray(in.ndc);
    let dist = disc_distance(d, -4.0);
    if dist.x < 0.0 { discard; }
    return vec4(sky_fog(vec3(0.0), dist), 1.0);
}

// rendertype_lines.vsh: screen-space stroke and camera-space depth separation.
fn outline_clip(vertex: u32, start: vec3<f32>, end: vec3<f32>, width: f32) -> vec4<f32> {
    let position = select(start, end, vertex >= 2u);
    let normal = normalize(end - start);
    let view_shrink = 1.0 - 1.0 / 256.0;
    let line_start = globals.view_proj * vec4((position * globals.outline_params.w) * view_shrink, 1.0);
    let line_end = globals.view_proj * vec4(((position + normal) * globals.outline_params.w) * view_shrink, 1.0);
    let ndc1 = line_start.xyz / line_start.w;
    let ndc2 = line_end.xyz / line_end.w;
    let screen = globals.outline_params.xy;
    let direction = normalize((ndc2.xy - ndc1.xy) * screen);
    var offset = vec2(-direction.y, direction.x) * width / screen;
    if offset.x < 0.0 { offset = -offset; }
    if vertex % 2u != 0u { offset = -offset; }
    return vec4((ndc1 + vec3(offset, 0.0)) * line_start.w, line_start.w);
}
struct LineOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) spherical: f32,
    @location(1) cylindrical: f32,
    @location(2) color: vec4<f32>,
}
@vertex fn vs_line(@builtin(vertex_index) vertex: u32,
    @location(0) start: vec3<f32>, @location(1) end: vec3<f32>,
    @location(2) argb: vec4<f32>, @location(3) width: f32) -> LineOut {
    let position = select(start, end, vertex >= 2u);
    var out: LineOut;
    out.clip = outline_clip(vertex, start, end, width);
    out.spherical = length(position);
    out.cylindrical = max(length(position.xz), abs(position.y));
    // ARGB in a little-endian u32 reads as B, G, R, A.
    out.color = argb.zyxw;
    return out;
}
@fragment fn fs_line(in: LineOut) -> @location(0) vec4<f32> {
    return apply_fog(in.color, in.spherical, in.cylindrical);
}
// Gizmo lines (rendertype_lines with a per-vertex colour and LineWidth in
// pixels; no layering transform).
struct DebugLineOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) spherical: f32,
    @location(1) cylindrical: f32,
    @location(2) color: vec4<f32>,
}
@vertex fn vs_debug_line(@builtin(vertex_index) vertex: u32,
    @location(0) start: vec3<f32>, @location(1) end: vec3<f32>,
    @location(2) argb: vec4<f32>, @location(3) width: f32) -> DebugLineOut {
    let position = select(start, end, vertex >= 2u);
    let view_shrink = 1.0 - 1.0 / 256.0;
    let line_start = globals.view_proj * vec4(position * view_shrink, 1.0);
    let line_end = globals.view_proj * vec4((position + (end - start)) * view_shrink, 1.0);
    let ndc1 = line_start.xyz / line_start.w;
    let ndc2 = line_end.xyz / line_end.w;
    let screen = globals.outline_params.xy;
    let direction = normalize((ndc2.xy - ndc1.xy) * screen);
    var offset = vec2(-direction.y, direction.x) * width / screen;
    if offset.x < 0.0 { offset = -offset; }
    if vertex % 2u != 0u { offset = -offset; }
    var out: DebugLineOut;
    out.clip = vec4((ndc1 + vec3(offset, 0.0)) * line_start.w, line_start.w);
    out.spherical = length(position);
    out.cylindrical = max(length(position.xz), abs(position.y));
    // ARGB in a little-endian u32 reads as B, G, R, A.
    out.color = argb.zyxw;
    return out;
}
@fragment fn fs_debug_line(in: DebugLineOut) -> @location(0) vec4<f32> {
    return apply_fog(in.color, in.spherical, in.cylindrical);
}
