//! The material stage of Horizon's own shader packs (docs/shaders.md): the pack's `material`
//! function gives the lit colour of each point of a block's surface, before the alpha test and
//! fog. Terrain still draws with Horizon's meshes, culling and draw lists; only its pipelines
//! change. Their shader is the pack's stage (`CheckedStage::source`), then a copy of
//! terrain.wgsl's terrain section whose names all take a `horizon_terrain_` prefix
//! (`wgsl_prefix.rs`), then entries that hand the pack what vanilla's `fs_solid` and
//! `fs_translucent` combine: the texture, the vertex tint, the light levels and the lightmap's
//! colour. They read the terrain's group 0, the flat draws' group 1 where those run, and the
//! pack's frame at group 3.

use horizon_shader_api::{StageKind, check::CheckedStage, stages::GROUP};

use super::native_post::{NativeFrame, present_constants};
use super::wgsl_prefix::{TERRAIN, prefixed, section};

const PREFIX: &str = "horizon_terrain_";

/// The entries around the pack's `material`: vanilla's vertex work without the lightmap
/// product, then the material, the alpha test and fog as `fs_solid` and `fs_translucent` do.
const ENTRIES: &str = "
// The manifest's `[material] fog`: false when the pack fogs its surfaces itself.
const horizon_material_fog: bool = __HORIZON_MATERIAL_FOG__;
fn horizon_material_fogged(color: vec4<f32>, spherical: f32, cylindrical: f32) -> vec4<f32> {
    if horizon_material_fog {
        return horizon_terrain_apply_fog(color, spherical, cylindrical);
    }
    return color;
}
struct HorizonMaterialOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) layer: u32,
    @location(2) tint: vec4<f32>,
    @location(3) light: vec2<f32>,
    @location(4) lightmap: vec3<f32>,
    @location(5) position: vec3<f32>,
    @location(6) spherical: f32,
    @location(7) cylindrical: f32,
    @location(8) @interpolate(flat) face: u32,
    @location(9) @interpolate(flat) fluid_quad: u32,
    @location(10) @interpolate(flat) emission: f32,
}
fn horizon_material_vertex(position: vec3<f32>, uv: vec2<f32>, layer: u32, color: vec4<f32>,
    light: vec2<u32>, origin: vec3<f32>) -> HorizonMaterialOut {
    let flags = u32(round(color.a * 255.0));
    let high = flags >> 4u;
    let fluid = high >= 8u && (high & 7u) < 6u;
    let face = min(high & 7u, 5u);
    let tier = 15u - (flags & 15u);
    let emission = select(min(f32(tier) * 7.0 / 15.0, 1.0), 0.0, tier == 0u);
    let block = max(f32(light.y), horizon_terrain_dynamic_block_light(position + origin));
    let sky = f32(light.x);
    let light_norm = min(vec2(block, sky) / 240.0, vec2(1.0));
    let pos = horizon_vertex_move(VertexInput(position + origin, uv,
        horizon_sprite_material(layer & 0x7fffu), light_norm, vec4(color.rgb, 1.0), face, u32(fluid)));
    var out: HorizonMaterialOut;
    out.clip = horizon_terrain_globals.view_proj * vec4(pos, 1.0);
    out.uv = uv;
    out.layer = layer;
    out.tint = vec4(color.rgb, 1.0);
    out.light = light_norm;
    out.lightmap = horizon_terrain_sample_lightmap(sky / 16.0, block / 16.0).rgb;
    out.position = pos;
    out.spherical = length(pos);
    out.cylindrical = max(length(pos.xz), abs(pos.y));
    out.face = face;
    out.fluid_quad = u32(fluid);
    out.emission = emission;
    return out;
}
@vertex fn horizon_material_vs(
    @location(0) position: vec3<f32>, @location(1) uv: vec2<u32>,
    @location(2) layer: u32, @location(3) color: vec4<f32>, @location(4) light: vec2<u32>,
    @location(5) origin: vec4<f32>) -> HorizonMaterialOut {
    return horizon_material_vertex(position, horizon_terrain_terrain_uv(uv, origin.w, color), layer,
        color, light, origin.xyz);
}
@vertex fn horizon_material_vs_flat(
    @builtin(vertex_index) vertex: u32,
    @location(0) position: vec3<f32>, @location(1) uv: vec2<u32>,
    @location(2) layer: u32, @location(3) color: vec4<f32>, @location(4) light: vec2<u32>
) -> HorizonMaterialOut {
    let origin = horizon_terrain_slot_origins[horizon_terrain_block_slots[vertex >> 8u]];
    return horizon_material_vertex(position, horizon_terrain_terrain_uv(uv, origin.w, color), layer,
        color, light, origin.xyz);
}
// The prelude's `block_normal_map` and `block_specular_map`: bound only when LabPBR maps exist
// so GLES devices (16 fragment sampled-texture limit) keep 2 spare slots.
__HORIZON_PBR_HELPERS__
__HORIZON_BLOCK_SPRITE__
fn horizon_block_sprite_size() -> vec2<f32> {
    return vec2<f32>(textureDimensions(horizon_terrain_sprites).xy);
}
// Aliases expected by horizon-shader-api's composed MATERIAL_HELPERS.
fn horizon_block_sample(uv: vec2<f32>, layer: u32, lod: f32) -> vec4<f32> {
    return horizon_block_sprite(uv, layer, lod);
}
fn horizon_block_size() -> vec2<f32> {
    return horizon_block_sprite_size();
}
fn horizon_material_color(in: HorizonMaterialOut, translucent: bool) -> vec4<f32> {
    let albedo = horizon_terrain_sprite(in.uv, in.layer & 0x7fffu);
    horizon_block_layer = in.layer & 0x7fffu;
    // The mip level of this point in the terrain sprite atlas: its own texels, as the sampler would pick.
    let texels = in.uv * horizon_block_sprite_size();
    let footprint = max(dot(dpdx(texels), dpdx(texels)), dot(dpdy(texels), dpdy(texels)));
    horizon_block_lod = max(0.5 * log2(max(footprint, 1e-8)), 0.0);
    // Water draws translucent and lava solid, so the pass resolves the fluid kind.
    let fluid = select(0u, select(2u, 1u, translucent), in.fluid_quad != 0u);
    let normal = horizon_material_normal(in.position);
    let tangent = horizon_material_tangent(in.position, in.uv, normal);
    let colored_light = horizon_terrain_native_colored_light(in.position);
    return material(MaterialInput(albedo, in.tint, in.light, in.lightmap, in.position, in.uv,
        translucent, horizon_sprite_tags(in.layer & 0x7fffu),
        horizon_sprite_material(in.layer & 0x7fffu), in.clip.xy / frame.resolution,
        in.face, fluid, in.emission, normal, tangent, colored_light, 0.0)).color;
}
@fragment fn horizon_material_fs_solid(in: HorizonMaterialOut) -> @location(0) vec4<f32> {
    let color = horizon_material_color(in, false);
    // Bit 15 of the layer marks opaque leaves (forceOpaque): no alpha cutout.
    if color.a < 0.5 && (in.layer & 0x8000u) == 0u { discard; }
    return horizon_material_fogged(vec4(color.rgb, 1.0), in.spherical, in.cylindrical);
}
@fragment fn horizon_material_fs_translucent(in: HorizonMaterialOut) -> @location(0) vec4<f32> {
    let color = horizon_material_color(in, true);
    if color.a < 0.01 { discard; }
    return horizon_material_fogged(color, in.spherical, in.cylindrical);
}
";

/// What terrain pipelines are built against: the renderer's layouts and constants.
pub struct TerrainShape<'a> {
    /// The terrain's group 0.
    pub globals: &'a wgpu::BindGroupLayout,
    /// Buffers & views for the sky's uniform-only group 0 and the material's compact group 0
    /// (keeps fragment sampled textures within OpenGL ES's 16-texture limit).
    pub globals_buffer: &'a wgpu::Buffer,
    pub mirror_globals_buffer: &'a wgpu::Buffer,
    pub sprite_views: &'a [wgpu::TextureView],
    pub sprite_sampler: &'a wgpu::Sampler,
    pub lightmap_view: &'a wgpu::TextureView,
    pub lightmap_sampler: &'a wgpu::Sampler,
    /// The flat draws' group 1, where they run (`flat.rs`).
    pub flat: Option<&'a wgpu::BindGroupLayout>,
    /// terrain.wgsl's `SPRITE_ARRAYS` and `SPRITE_SPLIT`.
    pub sprites: [f64; 2],
    /// The world target's colour format.
    pub format: wgpu::TextureFormat,
    /// The pack's tags of each tagged sprite layer, as `(layer, bits)`
    /// (`Manifest::sprite_tags`).
    pub sprite_tags: &'a [(u32, u32)],
    /// The pack's material id of each sprite layer with one, as `(layer, id)`
    /// (`Manifest::sprite_materials`).
    pub sprite_materials: &'a [(u32, u32)],
    /// The entities' group 0 (their atlas), for the shadow pass's entity draw.
    pub entities: &'a wgpu::BindGroupLayout,
    /// The weather's groups 0 and 1 (the entities' atlas, the fall clock), for the weather
    /// stage.
    pub weather_groups: [&'a wgpu::BindGroupLayout; 2],
    /// The resource packs' LabPBR maps (normals, specular), when they ship any.
    pub pbr: Option<&'a [wgpu::Texture; 2]>,
}

/// The pack's terrain pipelines: solid (with the cutout test) and translucent, for the
/// renderer's instanced draws and, where they run, its flat ones.
pub struct NativeMaterial {
    pub solid: wgpu::RenderPipeline,
    pub translucent: wgpu::RenderPipeline,
    pub flat: Option<(wgpu::RenderPipeline, wgpu::RenderPipeline)>,
    pub globals_group: wgpu::BindGroup,
    globals_layout: wgpu::BindGroupLayout,
    sprite_arrays: usize,
}

fn compact_terrain_layout(device: &wgpu::Device, sprite_arrays: usize) -> wgpu::BindGroupLayout {
    let vf = wgpu::ShaderStages::VERTEX_FRAGMENT;
    let sprite_array = wgpu::BindingType::Texture {
        sample_type: wgpu::TextureSampleType::Float { filterable: true },
        view_dimension: wgpu::TextureViewDimension::D2Array,
        multisampled: false,
    };
    let mut entries = vec![
        wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: vf,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        },
        wgpu::BindGroupLayoutEntry {
            binding: 1,
            visibility: vf,
            ty: sprite_array,
            count: None,
        },
        wgpu::BindGroupLayoutEntry {
            binding: 2,
            visibility: vf,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        },
        wgpu::BindGroupLayoutEntry {
            binding: 3,
            visibility: vf,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        },
        wgpu::BindGroupLayoutEntry {
            binding: 4,
            visibility: vf,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        },
    ];
    for k in 1..sprite_arrays.clamp(1, 8) {
        entries.push(wgpu::BindGroupLayoutEntry {
            binding: 4 + k as u32,
            visibility: vf,
            ty: sprite_array,
            count: None,
        });
    }
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Native shader pack terrain globals"),
        entries: &entries,
    })
}

fn compact_terrain_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    globals: &wgpu::Buffer,
    sprites: &[wgpu::TextureView],
    sprite_sampler: &wgpu::Sampler,
    lightmap: &wgpu::TextureView,
    lightmap_sampler: &wgpu::Sampler,
    sprite_arrays: usize,
) -> wgpu::BindGroup {
    let mut entries = vec![
        wgpu::BindGroupEntry {
            binding: 0,
            resource: globals.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 1,
            resource: wgpu::BindingResource::TextureView(&sprites[0]),
        },
        wgpu::BindGroupEntry {
            binding: 2,
            resource: wgpu::BindingResource::Sampler(sprite_sampler),
        },
        wgpu::BindGroupEntry {
            binding: 3,
            resource: wgpu::BindingResource::TextureView(lightmap),
        },
        wgpu::BindGroupEntry {
            binding: 4,
            resource: wgpu::BindingResource::Sampler(lightmap_sampler),
        },
    ];
    for k in 1..sprite_arrays.clamp(1, 8) {
        entries.push(wgpu::BindGroupEntry {
            binding: 4 + k as u32,
            resource: wgpu::BindingResource::TextureView(&sprites[k]),
        });
    }
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Native shader pack terrain globals"),
        layout,
        entries: &entries,
    })
}

fn pbr_helpers_wgsl(has_pbr: bool) -> &'static str {
    if has_pbr {
        "@group(3) @binding(12) var horizon_pbr_normals: texture_2d_array<f32>;\n\
@group(3) @binding(13) var horizon_pbr_specular: texture_2d_array<f32>;\n\
fn horizon_block_pbr_present() -> bool {\n\
    return textureDimensions(horizon_pbr_normals).x > 1u;\n\
}\n\
fn horizon_block_pbr_size() -> vec2<f32> {\n\
    return vec2<f32>(textureDimensions(horizon_pbr_normals).xy);\n\
}\n\
fn horizon_block_pbr(uv: vec2<f32>, layer: u32, lod: f32, map: u32) -> vec4<f32> {\n\
    if !horizon_block_pbr_present() || layer >= textureNumLayers(horizon_pbr_normals) {\n\
        return select(vec4<f32>(0.5, 0.5, 1.0, 1.0), vec4<f32>(0.0), map == 1u);\n\
    }\n\
    let s = horizon_terrain_sprite_sampler;\n\
    let scale = f32(textureDimensions(horizon_terrain_sprites).x)\n\
        / f32(max(textureDimensions(horizon_pbr_normals).x, 1u));\n\
    let l = max(lod - log2(max(scale, 1e-4)), 0.0);\n\
    if map == 0u {\n\
        return textureSampleLevel(horizon_pbr_normals, s, uv, i32(layer), l);\n\
    }\n\
    return textureSampleLevel(horizon_pbr_specular, s, uv, i32(layer), l);\n\
}"
    } else {
        "fn horizon_block_pbr_present() -> bool { return false; }\n\
fn horizon_block_pbr_size() -> vec2<f32> { return vec2<f32>(1.0); }\n\
fn horizon_block_pbr(uv: vec2<f32>, layer: u32, lod: f32, map: u32) -> vec4<f32> {\n\
    return select(vec4<f32>(0.5, 0.5, 1.0, 1.0), vec4<f32>(0.0), map == 1u);\n\
}"
    }
}

fn block_sprite_wgsl(sprite_arrays: usize) -> String {
    let arrays = sprite_arrays.clamp(1, 8);
    if arrays == 1 {
        return "fn horizon_block_sprite(uv: vec2<f32>, layer: u32, lod: f32) -> vec4<f32> {\n\
    let idx = layer & 0x7fffu;\n\
    let l = i32(idx % horizon_terrain_SPRITE_SPLIT);\n\
    return textureSampleLevel(horizon_terrain_sprites, horizon_terrain_sprite_sampler, uv, l, lod);\n\
}".to_owned();
    }
    let mut s = "fn horizon_block_sprite(uv: vec2<f32>, layer: u32, lod: f32) -> vec4<f32> {\n\
    let s = horizon_terrain_sprite_sampler;\n\
    let idx = layer & 0x7fffu;\n\
    let l = i32(idx % horizon_terrain_SPRITE_SPLIT);\n\
    switch idx / horizon_terrain_SPRITE_SPLIT {\n\
        case 0u: { return textureSampleLevel(horizon_terrain_sprites, s, uv, l, lod); }\n".to_owned();
    for k in 1..arrays - 1 {
        s += &format!(
            "        case {k}u: {{ return textureSampleLevel(horizon_terrain_sprites_{k}, s, uv, l, lod); }}\n"
        );
    }
    let last = arrays - 1;
    s += &format!(
        "        default: {{ return textureSampleLevel(horizon_terrain_sprites_{last}, s, uv, l, lod); }}\n    }}\n}}"
    );
    s
}

/// terrain.wgsl's terrain section (its globals, bindings, sampling, lighting and fog), with
/// every name it declares prefixed, unused extra `sprites_k` arrays removed, and unused
/// `emission_thresholds` stripped so GLES stays within 16 fragment sampled textures.
fn vanilla_terrain(sprite_arrays: usize) -> String {
    let arrays = sprite_arrays.clamp(1, 8);
    let raw = prefixed(
        section(TERRAIN, "struct Globals {", "// Sky (SkyRenderer)"),
        PREFIX,
    );
    let mut out = String::with_capacity(raw.len());
    let mut skip_solid_finish = false;
    for line in raw.split_inclusive('\n') {
        if skip_solid_finish {
            if line.trim_end() == "}" {
                skip_solid_finish = false;
            }
            continue;
        }
        let trimmed = line.trim_start();
        if trimmed.starts_with("@group(0) @binding(12) var horizon_terrain_emission_thresholds:") {
            continue;
        }
        if trimmed.starts_with("fn horizon_terrain_solid_finish(") {
            out += "fn horizon_terrain_solid_finish(in: horizon_terrain_TerrainOut, texel: vec4<f32>, color: vec4<f32>) -> vec4<f32> {\n    return horizon_terrain_apply_fog(vec4(color.rgb, 1.0), in.spherical, in.cylindrical);\n}\n";
            skip_solid_finish = true;
            continue;
        }
        let mut drop_decl = false;
        for k in arrays..8 {
            let needle = format!(
                "@group(0) @binding({}) var {PREFIX}sprites_{k}:",
                4 + k
            );
            if trimmed.starts_with(&needle) {
                drop_decl = true;
                break;
            }
        }
        if drop_decl {
            continue;
        }
        let mut patched = line.to_owned();
        for k in arrays..8 {
            let from = format!("{PREFIX}sprites_{k}");
            if patched.contains(&from) {
                patched = patched.replace(&from, &format!("{PREFIX}sprites"));
            }
        }
        out += &patched;
    }
    out
}

/// The function `name(layer)`, the value of each sprite layer in `table` and 0 for the rest:
/// `horizon_sprite_tags` (`MaterialInput.tags`) and `horizon_sprite_material`
/// (`MaterialInput.material`).
fn layer_table(name: &str, table: &[(u32, u32)]) -> String {
    let mut out = format!("fn {name}(layer: u32) -> u32 {{\n    switch layer {{\n");
    let mut table = table.to_vec();
    table.sort_unstable_by_key(|&(layer, value)| (value, layer));
    for group in table.chunk_by(|a, b| a.1 == b.1) {
        let layers: Vec<String> = group.iter().map(|(layer, _)| format!("{layer}u")).collect();
        out += &format!(
            "        case {}: {{ return {}u; }}\n",
            layers.join(", "),
            group[0].1
        );
    }
    out + "        default: { return 0u; }\n    }\n}\n"
}

fn override_ident(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix("override")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim_start();
    let ident_len = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .map(char::len_utf8)
        .sum::<usize>();
    (ident_len > 0).then(|| &rest[..ident_len])
}

/// Extracts the pack's `[vertex]` stage code after `<prelude>` and shared files
/// so all `override` constants (e.g. `waving_plants`), helper functions, and `fn vertex`
/// are linked into the material module without duplicating shared declarations.
fn vertex_shim(material_source: &str, vertex_stage: Option<&CheckedStage>) -> String {
    let mut out = String::new();
    if !material_source.contains("struct VertexInput {") {
        out += &horizon_shader_api::inputs::VERTEX_INPUT.wgsl();
    }
    if let Some(vs) = vertex_stage {
        // `stages::compose` already embeds `vertex.wgsl` inside `material_source`
        // for `StageKind::Material`; never emit a duplicate `fn vertex(...)`.
        if material_source.contains("fn vertex(") {
            out += "fn horizon_vertex_move(input: VertexInput) -> vec3<f32> { return vertex(input); }\n";
            return out;
        }
        let api = if material_source.contains("0.2 prelude") {
            horizon_shader_api::Api::V0_2
        } else {
            horizon_shader_api::Api::V0_1
        };
        let v_prelude = StageKind::Vertex.prelude(api);
        let m_prelude = StageKind::Material.prelude(api);
        let v_after = vs.source.strip_prefix(&v_prelude).unwrap_or(&vs.source);
        let m_after = material_source
            .strip_prefix(&m_prelude)
            .unwrap_or(material_source);

        // Strip common line-aligned prefix (texture declarations + shared WGSL files)
        let mut common_bytes = 0usize;
        for (vl, ml) in v_after.split_inclusive('\n').zip(m_after.split_inclusive('\n')) {
            if vl == ml {
                common_bytes += vl.len();
            } else {
                break;
            }
        }
        let vertex_own = &v_after[common_bytes..];

        // Collect override names already declared in material_source so we never emit duplicate overrides
        let existing_overrides: std::collections::HashSet<&str> = material_source
            .lines()
            .filter_map(override_ident)
            .collect();

        for line in vertex_own.split_inclusive('\n') {
            if let Some(id) = override_ident(line) {
                if existing_overrides.contains(id) {
                    continue;
                }
            }
            out += line;
        }
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out += "fn horizon_vertex_move(input: VertexInput) -> vec3<f32> { return vertex(input); }\n";
    } else {
        out += "fn horizon_vertex_move(input: VertexInput) -> vec3<f32> { return input.position; }\n";
    }
    out
}

fn shader_source(
    source: &str,
    vertex: Option<&CheckedStage>,
    tags: &[(u32, u32)],
    materials: &[(u32, u32)],
    fog: bool,
    sprite_arrays: usize,
    has_pbr: bool,
) -> String {
    let entries = ENTRIES
        .replace("__HORIZON_MATERIAL_FOG__", if fog { "true" } else { "false" })
        .replace("__HORIZON_PBR_HELPERS__", pbr_helpers_wgsl(has_pbr))
        .replace("__HORIZON_BLOCK_SPRITE__", &block_sprite_wgsl(sprite_arrays));
    format!(
        "{source}\n{}\n// Horizon's terrain (terrain.wgsl)\n{}{}{}{entries}",
        vertex_shim(source, vertex),
        vanilla_terrain(sprite_arrays),
        layer_table("horizon_sprite_tags", tags),
        layer_table("horizon_sprite_material", materials)
    )
}

/// The material's naga module, its errors in the stage's file.
fn module(
    stage: &CheckedStage,
    vertex: Option<&CheckedStage>,
    tags: &[(u32, u32)],
    materials: &[(u32, u32)],
    fog: bool,
    sprite_arrays: usize,
    has_pbr: bool,
) -> Result<naga::Module, String> {
    let text = shader_source(
        &stage.source,
        vertex,
        tags,
        materials,
        fog,
        sprite_arrays,
        has_pbr,
    );
    naga::front::wgsl::parse_str(&text)
        .map_err(|e| format!("{}: {}", stage.file, e.emit_to_string(&text)))
}

impl NativeMaterial {
    /// The pipelines of the pack's material `stage` with the option values `constants`.
    pub fn new(
        device: &wgpu::Device,
        shape: &TerrainShape<'_>,
        frame: &NativeFrame,
        stage: &CheckedStage,
        vertex_stage: Option<&CheckedStage>,
        constants: &[(String, f64)],
        fog: bool,
    ) -> Result<Self, String> {
        let sprite_arrays = (shape.sprites[0].round() as usize).clamp(1, 8);
        let module = module(
            stage,
            vertex_stage,
            shape.sprite_tags,
            shape.sprite_materials,
            fog,
            sprite_arrays,
            frame.has_pbr,
        )?;
        let globals_layout = compact_terrain_layout(device, sprite_arrays);
        let globals_group = compact_terrain_group(
            device,
            &globals_layout,
            shape.globals_buffer,
            shape.sprite_views,
            shape.sprite_sampler,
            shape.lightmap_view,
            shape.lightmap_sampler,
            sprite_arrays,
        );
        let mut constants = present_constants(&module, constants);
        let sprite_names = [
            "horizon_terrain_SPRITE_ARRAYS",
            "horizon_terrain_SPRITE_SPLIT",
        ];
        constants.extend(sprite_names.into_iter().zip(shape.sprites));
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(&stage.label),
            source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(module)),
        });
        let layout = |flat: Option<&wgpu::BindGroupLayout>| {
            let mut groups: [Option<&wgpu::BindGroupLayout>; GROUP as usize + 1] =
                Default::default();
            groups[0] = Some(&globals_layout);
            groups[1] = flat;
            groups[GROUP as usize] = Some(&frame.layout);
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Native shader pack terrain"),
                bind_group_layouts: &groups,
                ..Default::default()
            })
        };
        let instance_attributes = wgpu::vertex_attr_array![5=>Float32x4];
        let vertices = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<super::TerrainVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &super::TERRAIN_ATTRIBUTES,
        };
        let instances = wgpu::VertexBufferLayout {
            array_stride: 16,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &instance_attributes,
        };
        // As the renderer's terrain pipelines (gfx.rs): back faces culled, reversed depth.
        let pipeline = |layout: &wgpu::PipelineLayout,
                        vertex: &str,
                        buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
                        fragment: &str,
                        blend: Option<wgpu::BlendState>| {
            let options = wgpu::PipelineCompilationOptions {
                constants: &constants,
                ..Default::default()
            };
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(&stage.label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(vertex),
                    compilation_options: options.clone(),
                    buffers,
                },
                primitive: wgpu::PrimitiveState {
                    cull_mode: Some(wgpu::Face::Back),
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fragment),
                    compilation_options: options,
                    targets: &[Some(wgpu::ColorTargetState {
                        format: shape.format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let blend = Some(wgpu::BlendState::ALPHA_BLENDING);
        let instanced = layout(None);
        let buffers = [Some(vertices.clone()), Some(instances)];
        let solid = pipeline(
            &instanced,
            "horizon_material_vs",
            &buffers,
            "horizon_material_fs_solid",
            None,
        );
        let translucent = pipeline(
            &instanced,
            "horizon_material_vs",
            &buffers,
            "horizon_material_fs_translucent",
            blend,
        );
        let flat = shape.flat.map(|group| {
            let layout = layout(Some(group));
            let buffers = [Some(vertices.clone())];
            let vs = "horizon_material_vs_flat";
            (
                pipeline(&layout, vs, &buffers, "horizon_material_fs_solid", None),
                pipeline(
                    &layout,
                    vs,
                    &buffers,
                    "horizon_material_fs_translucent",
                    blend,
                ),
            )
        });
        if let Some(e) = pollster::block_on(scope.pop()) {
            return Err(format!("{}: {e}", stage.file));
        }
        Ok(Self {
            solid,
            translucent,
            flat,
            globals_group,
            globals_layout,
            sprite_arrays,
        })
    }

    pub fn rebuild_globals_group(
        &mut self,
        device: &wgpu::Device,
        globals: &wgpu::Buffer,
        sprites: &[wgpu::TextureView],
        sprite_sampler: &wgpu::Sampler,
        lightmap: &wgpu::TextureView,
        lightmap_sampler: &wgpu::Sampler,
    ) {
        self.globals_group = compact_terrain_group(
            device,
            &self.globals_layout,
            globals,
            sprites,
            sprite_sampler,
            lightmap,
            lightmap_sampler,
            self.sprite_arrays,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_shader_api::{MANIFEST, Pack, StageKind, check};

    fn stage(material: &str) -> CheckedStage {
        let manifest = "schema = 1\nid = \"t\"\nname = \"T\"\nversion = \"1\"\napi = \"0.1\"\n\
            [material]\nfile = \"material.wgsl\"\n\
            [[options]]\nid = \"gain\"\nname = \"Gain\"\ntype = \"float\"\n\
            default = 1.0\nmin = 0.0\nmax = 2.0\n";
        let files = [(MANIFEST, manifest), ("material.wgsl", material)]
            .map(|(n, t)| (n.to_owned(), t.as_bytes().to_vec()))
            .into();
        let mut report = check(&Pack::from_files(files).unwrap()).unwrap();
        assert_eq!(report.stages[0].kind, StageKind::Material);
        report.stages.remove(0)
    }

    #[test]
    fn vertex_stage_overrides_and_helpers_link_with_material() {
        let manifest = "schema = 1\nid = \"t\"\nname = \"T\"\nversion = \"1\"\napi = \"0.1\"\n\
            shared = [\"common.wgsl\"]\n\
            [vertex]\nfile = \"vertex.wgsl\"\n\
            [material]\nfile = \"material.wgsl\"\n\
            [[options]]\nid = \"waving_plants\"\nname = \"Waving Plants\"\ntype = \"bool\"\ndefault = true\n\
            [[options]]\nid = \"wind_speed\"\nname = \"Wind Speed\"\ntype = \"float\"\ndefault = 1.0\nmin = 0.0\nmax = 4.0\n";
        let common = "const WAVE_AMP: f32 = 0.05;\noverride wind_speed: f32 = 1.0;\n";
        let vertex = "override waving_plants: bool = true;\n\
            fn plant_sway(p: vec3<f32>) -> vec3<f32> {\n    \
                return p + vec3<f32>(sin(frame.time * wind_speed) * WAVE_AMP, 0.0, 0.0);\n\
            }\n\
            fn vertex(input: VertexInput) -> vec3<f32> {\n    \
                if !waving_plants {\n        \
                    return input.position;\n    \
                }\n    \
                return plant_sway(input.position);\n\
            }\n";
        let material = "fn material(input: MaterialInput) -> Surface {\n    \
                return Surface(input.albedo * clamp(wind_speed, 0.5, 1.5));\n\
            }\n";
        let files = [
            (MANIFEST, manifest),
            ("common.wgsl", common),
            ("vertex.wgsl", vertex),
            ("material.wgsl", material),
        ]
        .map(|(n, t)| (n.to_owned(), t.as_bytes().to_vec()))
        .into();
        let report = check(&Pack::from_files(files).unwrap()).unwrap();
        let vs = report.stages.iter().find(|s| s.kind == StageKind::Vertex);
        let ms = report
            .stages
            .iter()
            .find(|s| s.kind == StageKind::Material)
            .unwrap();
        let m = module(ms, vs, &[], &[], true, 1, false).expect("material + vertex with waving_plants compiles");
        let opts = [
            ("waving_plants".into(), 1.0),
            ("wind_speed".into(), 2.0),
        ];
        let constants = present_constants(&m, &opts);
        assert!(constants.contains(&("waving_plants", 1.0)));
        assert!(constants.contains(&("wind_speed", 2.0)));
    }

    #[test]
    fn the_terrain_takes_a_prefix_and_validates_with_a_pack() {
        let terrain = vanilla_terrain(8);
        for name in [
            "Globals",
            "globals",
            "sprites_7",
            "sprite",
            "SPRITE_SPLIT",
            "block_slots",
            "sample_lightmap",
            "apply_fog",
        ] {
            assert!(terrain.contains(&format!("{PREFIX}{name}")), "{name}");
        }
        assert!(!terrain.contains("fs_sky"), "the sky stays out");
        // A pack may use any name Horizon's terrain uses unprefixed.
        let own = "override gain: f32;\nconst PI: f32 = 3.0;\n\
            fn sprite(c: vec4<f32>) -> vec4<f32> { return c * PI; }\n\
            fn apply_fog(c: vec4<f32>) -> vec4<f32> { return c * gain; }\n\
            fn material(input: MaterialInput) -> Surface {\n    \
                let lit = input.albedo * input.tint * vec4(input.lightmap, 1.0);\n    \
                let t = vec2<i32>(input.screen * frame.resolution);\n    \
                let behind = textureLoad(opaque_color, t, 0) * textureLoad(opaque_depth, t, 0);\n    \
                let mirrored = textureSampleLevel(reflection, reflection_sampler, input.screen, 0.0);\n    \
                let kind = f32(input.face + input.fluid) * input.emission * mirrored.a;\n    \
                let frame_of = vec4(cross(input.normal, input.tangent.xyz) * input.tangent.w, kind);\n    \
                return Surface(apply_fog(sprite(lit)) + (behind + frame_of) * 0.0);\n}\n";
        let stage = stage(own);
        let tags = [(7, 1), (3, 1), (9, 2)];
        let materials = [(5, 1000)];
        assert!(layer_table("t", &tags).contains("case 3u, 7u: { return 1u; }"));
        let module = module(&stage, None, &tags, &materials, true, 1, false).unwrap();
        let info = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap_or_else(|e| {
            panic!(
                "{}",
                e.emit_to_string(&shader_source(&stage.source, None, &tags, &materials, true, 1, false))
            )
        });
        let entries: Vec<&str> = module
            .entry_points
            .iter()
            .map(|e| e.name.as_str())
            .collect();
        for entry in [
            "horizon_material_vs",
            "horizon_material_vs_flat",
            "horizon_material_fs_solid",
            "horizon_material_fs_translucent",
        ] {
            assert!(entries.contains(&entry), "{entry}");
        }
        drop(info);
        assert_eq!(
            present_constants(&module, &[("gain".into(), 1.5), ("other".into(), 1.0)]),
            [("gain", 1.5)]
        );
    }

    #[test]
    fn golden_hour_builtin_and_bundled_validate_vulkan_and_gles30() {
        fn check_spirv_and_gles(
            label: &str,
            m: &naga::Module,
            info: &naga::valid::ModuleInfo,
            constants: &naga::back::PipelineConstants,
            skip_flat: bool,
        ) {
            let (proc_mod, proc_info) = naga::back::pipeline_constants::process_overrides(
                m,
                info,
                None,
                constants,
            )
            .unwrap_or_else(|e| panic!("{label}: process_overrides failed: {e:?}"));
            let spv = naga::back::spv::write_vec(
                &proc_mod,
                &proc_info,
                &naga::back::spv::Options::default(),
                None,
            )
            .unwrap_or_else(|e| panic!("{label}: SPIR-V failed: {e:?}"));
            assert!(!spv.is_empty(), "{label}: empty SPIR-V");
            for ep in &proc_mod.entry_points {
                if skip_flat && ep.name.contains("_flat") {
                    continue;
                }
                let mut out = String::new();
                let glsl_opts = naga::back::glsl::Options {
                    version: naga::back::glsl::Version::Embedded {
                        version: 310,
                        is_webgl: false,
                    },
                    ..Default::default()
                };
                let pipe_opts = naga::back::glsl::PipelineOptions {
                    shader_stage: ep.stage,
                    entry_point: ep.name.clone(),
                    multiview: None,
                };
                let mut writer = naga::back::glsl::Writer::new(
                    &mut out,
                    &proc_mod,
                    &proc_info,
                    &glsl_opts,
                    &pipe_opts,
                    naga::proc::BoundsCheckPolicies::default(),
                )
                .unwrap_or_else(|e| panic!("{label}::{}: GLES init failed: {e:?}", ep.name));
                writer
                    .write()
                    .unwrap_or_else(|e| panic!("{label}::{}: GLES write failed: {e:?}", ep.name));
                assert!(!out.is_empty(), "{label}::{}: empty GLES output", ep.name);
                // Guard against invalid GLSL ES 3.x calls on `sampler2DShadow` (PowerVR Rogue GE8320).
                let shadow_vars: Vec<String> = out
                    .lines()
                    .filter(|l| l.contains("sampler2DShadow "))
                    .filter_map(|l| l.split_whitespace().last())
                    .map(|s| s.trim_end_matches(';').to_owned())
                    .collect();
                for sv in &shadow_vars {
                    assert!(
                        !out.contains(&format!("texelFetch({sv},")),
                        "{label}::{}: invalid texelFetch on sampler2DShadow `{sv}`",
                        ep.name
                    );
                    assert!(
                        !out.contains(&format!("textureLod({sv},")),
                        "{label}::{}: invalid textureLod on sampler2DShadow `{sv}`",
                        ep.name
                    );
                }
            }
        }

        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.local/android/gradle-assets/shaderpacks");
        let bundled = dir.join("golden_hour.hshader");
        assert!(
            bundled.is_file(),
            "missing flagship shader at {}",
            bundled.display()
        );
        let hshaders: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|x| x.path()))
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("hshader"))
            .collect();
        assert!(
            hshaders.len() >= 2,
            "expected real Horizon bundled shader packs (golden_hour + golden_hour_0_2) in {}, found {}",
            dir.display(),
            hshaders.len()
        );
        for path in &hshaders {
            let pack = Pack::read(path)
                .unwrap_or_else(|e| panic!("Pack::read {} failed: {e}", path.display()));
            check(&pack)
                .unwrap_or_else(|p| panic!("{} check failed: {p:?}", path.display()));
        }

        let builtin = horizon_shader_api::builtin_shader_pack("golden_hour")
            .expect("golden_hour builtin pack missing");
        let disk = Pack::read(&bundled).expect("Pack::read golden_hour.hshader failed");
        for (label, pack) in [("builtin", builtin), ("bundled", disk)] {
            let report = check(&pack).unwrap_or_else(|p| panic!("{label} check failed: {p:?}"));
            assert_eq!(report.manifest.id, "golden_hour");
            // Validate every standalone stage for both Vulkan SPIR-V & GLSL ES 3.10.
            for stage in &report.stages {
                if stage.kind == StageKind::Material {
                    continue;
                }
                let m = naga::front::wgsl::parse_str(&stage.source).unwrap_or_else(|e| {
                    panic!(
                        "{label} ({}): wgsl parse failed: {}",
                        stage.file,
                        e.emit_to_string(&stage.source)
                    )
                });
                let info = naga::valid::Validator::new(
                    naga::valid::ValidationFlags::all(),
                    naga::valid::Capabilities::all(),
                )
                .validate(&m)
                .unwrap_or_else(|e| panic!("{label} ({}): validate failed: {e:?}", stage.file));
                for tier in [0.0f64, 1.0, 2.0] {
                    for style in [0.0f64, 1.0, 2.0] {
                        let mut pc = naga::back::PipelineConstants::default();
                        for (_, ov) in m.overrides.iter() {
                            if let Some(name) = &ov.name {
                                let val = match name.as_str() {
                                    "perf_tier" => tier,
                                    "visual_style" => style,
                                    "waving_world" | "bloom" => 1.0,
                                    "fog_density" => 1.0,
                                    _ => continue,
                                };
                                pc.insert(name.clone(), val);
                            }
                        }
                        let (pm, pi) = naga::back::pipeline_constants::process_overrides(
                            &m, &info, None, &pc,
                        )
                        .unwrap_or_else(|e| {
                            panic!(
                                "{label} ({}) t={tier} s={style}: process_overrides failed: {e:?}",
                                stage.file
                            )
                        });
                        let spv = naga::back::spv::write_vec(
                            &pm,
                            &pi,
                            &naga::back::spv::Options::default(),
                            None,
                        )
                        .unwrap_or_else(|e| {
                            panic!(
                                "{label} ({}) t={tier} s={style}: SPIR-V failed: {e:?}",
                                stage.file
                            )
                        });
                        assert!(!spv.is_empty());
                        check_spirv_and_gles(
                            &format!("{label}[{},t={tier},s={style}]", stage.file),
                            &m,
                            &info,
                            &pc,
                            false,
                        );
                    }
                }
            }
            // Validate composed material+vertex stage across all (perf_tier, visual_style) combos
            // for BOTH Vulkan SPIR-V and GLSL ES 3.10.
            // Sky/post-only packs (golden_hour / golden_hour_0_2) have no material stage;
            // their standalone stages were validated above.
            let Some(mat) = report.stages.iter().find(|s| s.kind == StageKind::Material) else {
                continue;
            };
            let vertex = report.stages.iter().find(|s| s.kind == StageKind::Vertex);
            let tags = pack.manifest.sprite_tags(std::iter::empty());
            let materials = pack.manifest.sprite_materials(std::iter::empty());
            let m = module(mat, vertex, &tags, &materials, report.material_fog, 1, false)
                .unwrap_or_else(|e| panic!("{label} material module failed: {e}"));
            let info = naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::all(),
            )
            .validate(&m)
            .unwrap_or_else(|e| panic!("{label} material naga validate failed: {e:?}"));
            // Verify GLES 16-sampled-texture budget for PowerVR/GLES array splits (1, 4, 8 without PBR; 1, 4, 6 with PBR).
            for (arrays, has_pbr) in [(1usize, false), (4, false), (8, false), (1, true), (4, true), (6, true)] {
                let g0_textures = arrays + 1; // sprites_0..k + lightmap (no emission_thresholds)
                let g3_textures = if has_pbr { 9 } else { 7 }; // omit blank LabPBR slots when absent
                assert!(
                    g0_textures + g3_textures <= 16,
                    "{label}: fragment sampled textures {} > 16 (arrays={arrays}, pbr={has_pbr})",
                    g0_textures + g3_textures
                );
                let mm = module(mat, vertex, &tags, &materials, report.material_fog, arrays, has_pbr)
                    .unwrap_or_else(|e| panic!("{label} arrays={arrays} pbr={has_pbr} parse failed: {e}"));
                let mi = naga::valid::Validator::new(
                    naga::valid::ValidationFlags::all(),
                    naga::valid::Capabilities::all(),
                )
                .validate(&mm)
                .unwrap_or_else(|e| panic!("{label} arrays={arrays} pbr={has_pbr} validate failed: {e:?}"));
                let mut pc = naga::back::PipelineConstants::default();
                pc.insert("horizon_terrain_SPRITE_ARRAYS".into(), arrays as f64);
                pc.insert("horizon_terrain_SPRITE_SPLIT".into(), 256.0);
                for (_, ov) in mm.overrides.iter() {
                    if let Some(name) = &ov.name {
                        match name.as_str() {
                            "perf_tier" | "visual_style" => { pc.insert(name.clone(), 0.0); }
                            "waving_world" => { pc.insert(name.clone(), 1.0); }
                            _ => {}
                        }
                    }
                }
                check_spirv_and_gles(
                    &format!("{label}[arrays={arrays},pbr={has_pbr}]"),
                    &mm,
                    &mi,
                    &pc,
                    true,
                );
            }
            for tier in [0.0f64, 1.0, 2.0] {
                for style in [0.0f64, 1.0, 2.0] {
                    let mut pc = naga::back::PipelineConstants::default();
                    pc.insert("horizon_terrain_SPRITE_ARRAYS".into(), 1.0);
                    pc.insert("horizon_terrain_SPRITE_SPLIT".into(), 1024.0);
                    for (_, ov) in m.overrides.iter() {
                        if let Some(name) = &ov.name {
                            match name.as_str() {
                                "perf_tier" => {
                                    pc.insert(name.clone(), tier);
                                }
                                "visual_style" => {
                                    pc.insert(name.clone(), style);
                                }
                                "waving_world" => {
                                    pc.insert(name.clone(), 1.0);
                                }
                                _ => {}
                            }
                        }
                    }
                    check_spirv_and_gles(
                        &format!("{label}[tier={tier},style={style}]"),
                        &m,
                        &info,
                        &pc,
                        true,
                    );
                }
            }
        }
    }
}
