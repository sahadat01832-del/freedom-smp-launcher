//! `.glb` parser: positions, normals, UVs, `JOINTS_0` / `WEIGHTS_0`, base-color
//! texture and glTF inverse bind matrices, capped to 64 GPU-safe joints with
//! extra hair/skirt bones remapped to their nearest kept parent.

use std::collections::{HashMap, HashSet};

use glam::{Mat4, Vec3};
use gltf::animation::util::ReadOutputs;

pub const MAX_JOINTS: usize = 64;

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub joints: [u32; 4],
    pub weights: [f32; 4],
}

#[derive(Clone, Debug)]
pub struct TextureData {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl TextureData {
    #[must_use]
    pub fn white() -> Self {
        Self {
            width: 2,
            height: 2,
            rgba: vec![255; 2 * 2 * 4],
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct BoneMap {
    pub hips: Option<usize>,
    pub spine: Option<usize>,
    pub chest: Option<usize>,
    pub head: Option<usize>,
    pub arm_l: Option<usize>,
    pub arm_r: Option<usize>,
    pub leg_l: Option<usize>,
    pub leg_r: Option<usize>,
}

#[derive(Clone, Debug)]
pub enum ChannelValues {
    Translation(Vec<[f32; 3]>),
    Rotation(Vec<[f32; 4]>),
    Scale(Vec<[f32; 3]>),
}

#[derive(Clone, Debug)]
pub struct AnimChannel {
    pub node: usize,
    pub times: Vec<f32>,
    pub values: ChannelValues,
}

#[derive(Clone, Debug)]
pub struct AnimClip {
    pub name: String,
    pub channels: Vec<AnimChannel>,
    pub duration: f32,
}

pub struct GltfModel {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    pub texture: TextureData,
    /// Kept joint index -> glTF node index.
    pub joint_nodes: Vec<usize>,
    /// Kept joint index -> parent kept joint index (`-1` for root).
    pub joint_parent: Vec<i32>,
    /// Rest local transform per kept joint.
    pub rest_local: Vec<Mat4>,
    /// Inverse bind matrix per kept joint.
    pub inverse_bind: Vec<Mat4>,
    pub joint_names: Vec<String>,
    pub clips: Vec<AnimClip>,
    pub has_skin: bool,
    pub bone_map: BoneMap,
}

impl GltfModel {
    #[must_use]
    pub fn joint_count(&self) -> usize {
        self.joint_nodes.len()
    }

    #[must_use]
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }
}

fn is_core_bone(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    const KEYS: &[&str] = &[
        "hip", "pelvis", "root", "spine", "chest", "neck", "head", "arm", "shoulder",
        "clavicle", "hand", "wrist", "leg", "thigh", "calf", "shin", "foot", "ankle", "toe",
    ];
    KEYS.iter().any(|k| l.contains(k))
}

fn node_globals(doc: &gltf::Document) -> Vec<Mat4> {
    let count = doc.nodes().len();
    let mut parent = vec![usize::MAX; count];
    for node in doc.nodes() {
        for child in node.children() {
            parent[child.index()] = node.index();
        }
    }
    let locals: Vec<Mat4> = doc
        .nodes()
        .map(|n| Mat4::from_cols_array_2d(&n.transform().matrix()))
        .collect();
    let mut globals = vec![Mat4::IDENTITY; count];
    for i in 0..count {
        let mut chain = Vec::new();
        let mut cur = i;
        let mut guard = 0usize;
        while cur != usize::MAX && guard < 1024 {
            chain.push(cur);
            cur = parent[cur];
            guard += 1;
        }
        let mut m = Mat4::IDENTITY;
        for &n in chain.iter().rev() {
            m *= locals[n];
        }
        globals[i] = m;
    }
    globals
}

fn choose_kept_joints(doc: &gltf::Document, old_joints: &[usize]) -> Vec<usize> {
    if old_joints.len() <= MAX_JOINTS {
        return old_joints.to_vec();
    }
    let mut parent = vec![usize::MAX; doc.nodes().len()];
    for node in doc.nodes() {
        for child in node.children() {
            parent[child.index()] = node.index();
        }
    }
    let joint_set: HashSet<usize> = old_joints.iter().copied().collect();
    let mut keep: HashSet<usize> = HashSet::new();
    for &j in old_joints {
        if is_core_bone(doc.nodes().nth(j).and_then(|n| n.name().map(str::to_string)).as_deref().unwrap_or("")) {
            // Keep this core bone and its joint ancestors.
            let mut cur = j;
            let mut guard = 0;
            while cur != usize::MAX && guard < 1024 && joint_set.contains(&cur) {
                keep.insert(cur);
                cur = parent[cur];
                guard += 1;
            }
        }
    }
    if keep.is_empty() {
        return old_joints[..MAX_JOINTS].to_vec();
    }
    // Fill remaining slots with parents-then-children (keeps flexible hair/skirt first).
    let mut changed = true;
    while changed && keep.len() < MAX_JOINTS {
        changed = false;
        for &j in old_joints {
            if keep.len() >= MAX_JOINTS {
                break;
            }
            if keep.contains(&j) {
                continue;
            }
            let p = parent[j];
            if p != usize::MAX && keep.contains(&p) {
                keep.insert(j);
                changed = true;
            }
        }
    }
    for &j in old_joints {
        if keep.len() >= MAX_JOINTS {
            break;
        }
        keep.insert(j);
    }
    old_joints
        .iter()
        .copied()
        .filter(|j| keep.contains(j))
        .collect()
}

fn to_rgba(img: &gltf::image::Data) -> Vec<u8> {
    use gltf::image::Format;
    let pixels = &img.pixels;
    match img.format {
        Format::R8 => pixels.iter().flat_map(|&r| [r, r, r, 255]).collect(),
        Format::R8G8 => pixels
            .chunks_exact(2)
            .flat_map(|c| [c[0], c[0], c[0], c[1]])
            .collect(),
        Format::R8G8B8 => pixels
            .chunks_exact(3)
            .flat_map(|c| [c[0], c[1], c[2], 255])
            .collect(),
        Format::R8G8B8A8 => pixels.clone(),
        Format::B8G8R8 => pixels
            .chunks_exact(3)
            .flat_map(|c| [c[2], c[1], c[0], 255])
            .collect(),
        Format::B8G8R8A8 => pixels
            .chunks_exact(4)
            .flat_map(|c| [c[2], c[1], c[0], c[3]])
            .collect(),
        _ => {
            if pixels.len() == (img.width * img.height * 4) as usize {
                pixels.clone()
            } else {
                vec![255; (img.width * img.height * 4) as usize]
            }
        }
    }
}

fn normalize_weights(w: [f32; 4]) -> [f32; 4] {
    let sum = w[0].max(0.0) + w[1].max(0.0) + w[2].max(0.0) + w[3].max(0.0);
    if sum <= 1e-6 {
        return [1.0, 0.0, 0.0, 0.0];
    }
    [
        w[0].max(0.0) / sum,
        w[1].max(0.0) / sum,
        w[2].max(0.0) / sum,
        w[3].max(0.0) / sum,
    ]
}

fn fuzzy_bone_map(names: &[String]) -> BoneMap {
    let mut map = BoneMap::default();
    let mut spine_candidates: Vec<usize> = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let l = name.to_ascii_lowercase();
        let left = l.contains("left") || l.ends_with("_l") || l.contains("_l_") || l.ends_with(".l");
        let right = l.contains("right") || l.ends_with("_r") || l.contains("_r_") || l.ends_with(".r");
        if map.hips.is_none() && (l.contains("hips") || l.contains("pelvis")) {
            map.hips = Some(i);
        }
        if l.contains("spine") {
            spine_candidates.push(i);
        }
        if map.chest.is_none() && (l.contains("chest") || l.contains("spine2") || l.contains("upperchest")) {
            map.chest = Some(i);
        }
        if map.head.is_none() && l.contains("head") && !l.contains("headwear") {
            map.head = Some(i);
        }
        let armish = l.contains("arm") || l.contains("shoulder") || l.contains("clavicle");
        if armish {
            if map.arm_l.is_none() && left {
                map.arm_l = Some(i);
            }
            if map.arm_r.is_none() && right {
                map.arm_r = Some(i);
            }
        }
        let legish = l.contains("thigh") || l.contains("leg") || l.contains("calf");
        if legish {
            if map.leg_l.is_none() && left {
                map.leg_l = Some(i);
            }
            if map.leg_r.is_none() && right {
                map.leg_r = Some(i);
            }
        }
    }
    if map.spine.is_none() {
        map.spine = spine_candidates.first().copied();
    }
    if map.chest.is_none() {
        map.chest = spine_candidates.get(1).copied().or(map.spine);
    }
    // Fallback skeleton layout for unnamed / non-standard rigs.
    let n = names.len();
    if n > 0 {
        map.hips.get_or_insert(0);
        map.spine.get_or_insert(n / 4);
        map.chest.get_or_insert(n / 3);
        map.head.get_or_insert(n.saturating_sub(1));
        map.arm_l.get_or_insert(n / 3 + 1);
        map.arm_r.get_or_insert(n / 3 + 2);
        map.leg_l.get_or_insert(n / 2);
        map.leg_r.get_or_insert((n / 2 + 1).min(n - 1));
    }
    map
}

/// Parses a `.glb` byte buffer into a GPU-ready CPU model.
pub fn parse_glb(bytes: &[u8]) -> Result<GltfModel, String> {
    let (doc, buffers, images) =
        gltf::import_slice(bytes).map_err(|e| format!("glTF import failed: {e}"))?;
    let globals = node_globals(&doc);

    // --- Skin / joints (capped to <= 64 GPU-safe joints) ---
    let skin = doc.skins().next();
    let old_joints: Vec<usize> = skin
        .as_ref()
        .map(|s| s.joints().map(|j| j.index()).collect())
        .unwrap_or_default();
    let skin_has_joints = !old_joints.is_empty();
    let kept_old = choose_kept_joints(&doc, &old_joints);
    let old_to_new: HashMap<usize, usize> = kept_old
        .iter()
        .enumerate()
        .map(|(new, &old)| (old, new))
        .collect();

    let mut node_parent = vec![usize::MAX; doc.nodes().len()];
    for node in doc.nodes() {
        for child in node.children() {
            node_parent[child.index()] = node.index();
        }
    }
    let mut joint_names = Vec::with_capacity(kept_old.len());
    let mut joint_nodes = Vec::with_capacity(kept_old.len());
    let mut rest_local = Vec::with_capacity(kept_old.len());
    let mut joint_parent: Vec<i32> = Vec::with_capacity(kept_old.len());
    let mut inverse_bind = Vec::with_capacity(kept_old.len());
    let ibm_all: Vec<Mat4> = skin
        .as_ref()
        .and_then(|s| {
            let reader = s.reader(|b| buffers.get(b.index()).map(|d| d.0.as_slice()));
            reader
                .read_inverse_bind_matrices()
                .map(|it| it.map(|m| Mat4::from_cols_array_2d(&m)).collect())
        })
        .unwrap_or_default();
    for &old in &kept_old {
        let node = doc.nodes().nth(old).ok_or_else(|| "joint node missing".to_string())?;
        joint_names.push(node.name().unwrap_or("").to_string());
        joint_nodes.push(old);
        rest_local.push(Mat4::from_cols_array_2d(&node.transform().matrix()));
        inverse_bind.push(ibm_all.get(old).copied().unwrap_or(Mat4::IDENTITY));
        // Nearest kept joint ancestor.
        let mut p = node_parent[old];
        let mut guard = 0usize;
        let mut parent_new = -1i32;
        while p != usize::MAX && guard < 1024 {
            if let Some(&np) = old_to_new.get(&p) {
                parent_new = np as i32;
                break;
            }
            p = node_parent[p];
            guard += 1;
        }
        joint_parent.push(parent_new);
    }
    let has_skin = skin_has_joints && !joint_nodes.is_empty();

    // --- Geometry + base-color texture ---
    let mut vertices: Vec<Vertex> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let mut texture: Option<TextureData> = None;

    for node in doc.nodes() {
        let Some(mesh) = node.mesh() else {
            continue;
        };
        let node_global = globals.get(node.index()).copied().unwrap_or(Mat4::IDENTITY);
        for prim in mesh.primitives() {
            let reader = prim.reader(|b| buffers.get(b.index()).map(|d| d.0.as_slice()));
            let Some(pos_iter) = reader.read_positions() else {
                continue;
            };
            let positions: Vec<[f32; 3]> = pos_iter.collect();
            if positions.is_empty() {
                continue;
            }
            let normals: Vec<[f32; 3]> = reader
                .read_normals()
                .map(|it| it.collect())
                .unwrap_or_default();
            let uvs: Vec<[f32; 2]> = reader
                .read_tex_coords(0)
                .map(|t| t.into_f32().collect())
                .unwrap_or_default();
            let joints_old: Vec<[u16; 4]> = reader
                .read_joints(0)
                .map(|j| j.into_u16().collect())
                .unwrap_or_default();
            let weights: Vec<[f32; 4]> = reader
                .read_weights(0)
                .map(|w| w.into_f32().collect())
                .unwrap_or_default();
            let prim_indices: Vec<u32> = reader
                .read_indices()
                .map(|i| i.into_u32().collect())
                .unwrap_or_else(|| (0..positions.len() as u32).collect());
            let prim_skinned = has_skin && !joints_old.is_empty() && !weights.is_empty();

            if texture.is_none()
                && let Some(tex) = prim.material().pbr_metallic_roughness().base_color_texture()
            {
                let src_index = tex.texture().source().index();
                if let Some(img) = images.get(src_index) {
                    let rgba = to_rgba(img);
                    if rgba.len() == (img.width * img.height * 4) as usize && img.width > 0 && img.height > 0 {
                        texture = Some(TextureData {
                            width: img.width,
                            height: img.height,
                            rgba,
                        });
                    }
                }
            }

            let base = vertices.len() as u32;
            for (i, p) in positions.iter().enumerate() {
                let (pos, normal) = if prim_skinned {
                    (
                        *p,
                        normals.get(i).copied().unwrap_or([0.0, 1.0, 0.0]),
                    )
                } else {
                    let wp = node_global.transform_point3(Vec3::from(*p));
                    let wn = node_global
                        .transform_vector3(Vec3::from(normals.get(i).copied().unwrap_or([0.0, 1.0, 0.0])))
                        .normalize_or_zero();
                    (wp.to_array(), wn.to_array())
                };
                let uv = uvs.get(i).copied().unwrap_or([0.0, 0.0]);
                let (joints, weights) = if prim_skinned {
                    let jold = joints_old[i];
                    let mut mapped = [0u32; 4];
                    let mut wt = [0f32; 4];
                    for k in 0..4 {
                        let old = jold[k] as usize;
                        // Extra bone remapped to nearest kept ancestor joint.
                        let new_idx = old_to_new.get(&old).copied().unwrap_or_else(|| {
                            let mut cur = old;
                            let mut guard = 0usize;
                            while cur != usize::MAX && guard < 1024 {
                                if let Some(&idx) = old_to_new.get(&cur) {
                                    return idx;
                                }
                                cur = node_parent.get(cur).copied().unwrap_or(usize::MAX);
                                guard += 1;
                            }
                            0
                        });
                        mapped[k] = new_idx as u32;
                        wt[k] = weights.get(i).map_or(0.0, |w| w[k]);
                    }
                    (mapped, normalize_weights(wt))
                } else {
                    ([0u32; 4], [0f32; 4])
                };
                vertices.push(Vertex {
                    pos,
                    normal,
                    uv,
                    joints,
                    weights,
                });
            }
            indices.extend(prim_indices.iter().map(|i| base.saturating_add(*i)));
        }
    }
    if vertices.is_empty() || indices.is_empty() {
        return Err("glb contains no triangle geometry".to_string());
    }

    // --- glTF animation clips ---
    let kept_node_set: HashSet<usize> = joint_nodes.iter().copied().collect();
    let mut clips = Vec::new();
    for anim in doc.animations() {
        let mut channels = Vec::new();
        let mut duration = 0.0f32;
        for ch in anim.channels() {
            let target = ch.target();
            let Some(node_index) = target.node().map(|n| n.index()) else {
                continue;
            };
            if !kept_node_set.contains(&node_index) {
                continue;
            }
            let reader = ch.reader(|b| buffers.get(b.index()).map(|d| d.0.as_slice()));
            let times: Vec<f32> = reader
                .read_inputs()
                .map(|it| it.collect())
                .unwrap_or_default();
            if times.is_empty() {
                continue;
            }
            let Some(outputs) = reader.read_outputs() else {
                continue;
            };
            let values = match outputs {
                ReadOutputs::Translations(it) => ChannelValues::Translation(it.collect()),
                ReadOutputs::Rotations(rot) => ChannelValues::Rotation(rot.into_f32().collect()),
                ReadOutputs::Scales(it) => ChannelValues::Scale(it.collect()),
                ReadOutputs::MorphTargetWeights(_) => continue,
            };
            if let Some(last) = times.last() {
                duration = duration.max(*last);
            }
            channels.push(AnimChannel {
                node: node_index,
                times,
                values,
            });
        }
        if !channels.is_empty() {
            clips.push(AnimClip {
                name: anim.name().unwrap_or("clip").to_string(),
                channels,
                duration,
            });
        }
    }

    let bone_map = fuzzy_bone_map(&joint_names);

    Ok(GltfModel {
        vertices,
        indices,
        texture: texture.unwrap_or_else(TextureData::white),
        joint_nodes,
        joint_parent,
        rest_local,
        inverse_bind,
        joint_names,
        clips,
        has_skin,
        bone_map,
    })
}
