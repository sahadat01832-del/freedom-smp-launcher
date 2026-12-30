//! `.glb` parser: positions, normals, UVs, `JOINTS_0` / `WEIGHTS_0`, base-color
//! texture and glTF inverse bind matrices, capped to 64 GPU-safe joints with
//! extra hair/skirt bones remapped to their nearest kept parent.

use std::collections::{HashMap, HashSet};

use glam::{Mat4, Vec3};
use gltf::animation::util::ReadOutputs;

pub const MAX_JOINTS: usize = 64;
pub const MAX_SECONDARY_BONES: usize = 16;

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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BoneMap {
    pub hips: Option<usize>,
    pub spine: Option<usize>,
    pub chest: Option<usize>,
    pub neck: Option<usize>,
    pub head: Option<usize>,
    pub shoulder_l: Option<usize>,
    pub shoulder_r: Option<usize>,
    pub arm_l: Option<usize>,
    pub arm_r: Option<usize>,
    pub forearm_l: Option<usize>,
    pub forearm_r: Option<usize>,
    pub hand_l: Option<usize>,
    pub hand_r: Option<usize>,
    pub leg_l: Option<usize>,
    pub leg_r: Option<usize>,
    pub shin_l: Option<usize>,
    pub shin_r: Option<usize>,
    pub foot_l: Option<usize>,
    pub foot_r: Option<usize>,
    /// Secondary flow bones (kept within `MAX_JOINTS = 64`) for zero-alloc
    /// damped spring hair & skirt physics.
    pub hair: [Option<usize>; MAX_SECONDARY_BONES],
    pub hair_count: u8,
    pub skirt: [Option<usize>; MAX_SECONDARY_BONES],
    pub skirt_count: u8,
}

impl BoneMap {
    #[inline]
    #[must_use]
    pub fn hair_bones(&self) -> &[Option<usize>] {
        &self.hair[..(self.hair_count as usize).min(MAX_SECONDARY_BONES)]
    }

    #[inline]
    #[must_use]
    pub fn skirt_bones(&self) -> &[Option<usize>] {
        &self.skirt[..(self.skirt_count as usize).min(MAX_SECONDARY_BONES)]
    }

    #[inline]
    #[must_use]
    pub fn has_secondary_flow(&self) -> bool {
        self.hair_count > 0 || self.skirt_count > 0
    }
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
    /// Product of local transforms of all non-kept ancestor nodes between this
    /// joint's kept parent (or scene root) and this joint node. Preserves
    /// Sketchfab / FBX root scale & axis conversion (e.g. `0.01` cm -> m).
    pub joint_prefix: Vec<Mat4>,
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
        "hip", "pelvis", "root", "spine", "chest", "neck", "head", "arm", "forearm", "elbow",
        "shoulder", "clavicle", "collar", "hand", "wrist", "leg", "upleg", "thigh", "calf",
        "shin", "knee", "foot", "ankle", "toe", "upperbody", "lowerbody", "kata", "ude",
        "hiji", "tekubi", "ashi", "hiza", "ashikubi", "koshi", "kubi", "atama",
    ];
    if KEYS.iter().any(|k| l.contains(k)) {
        return true;
    }
    const JP_KEYS: &[&str] = &[
        "腰", "下半身", "上半身", "首", "頭", "肩", "腕", "ひじ", "肘", "手首", "手", "足",
        "ひざ", "膝", "足首",
    ];
    JP_KEYS.iter().any(|k| name.contains(k))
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

fn is_secondary_flow_bone(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    if l.contains("eyebrow")
        || l.contains("eyelash")
        || l.contains("eyelid")
        || l.contains("_ik")
        || l.contains(".ik")
        || l.ends_with("_end")
        || l.ends_with(".end")
    {
        return false;
    }
    const KEYS: &[&str] = &[
        "hair", "ponytail", "twintail", "bangs", "ahoge", "braid", "skirt", "dress", "ribbon",
        "cape", "cloth", "frill", "tail", "piao",
    ];
    if KEYS.iter().any(|k| l.contains(k)) {
        return true;
    }
    const JP_KEYS: &[&str] = &[
        "髪", "前髪", "後髪", "横髪", "ツインテ", "ポニテ", "アホ毛", "スカート", "リボン",
        "マント", "フリル", "裾", "尻尾",
    ];
    JP_KEYS.iter().any(|k| name.contains(k))
}

fn classify_secondary_bone(raw: &str, tokens: &[String]) -> Option<bool> {
    // Returns Some(true) for hair, Some(false) for skirt/cloth/ribbon/piao, None otherwise.
    let lower = raw.to_ascii_lowercase();
    if lower.contains("ik")
        || tokens
            .iter()
            .any(|t| matches!(t.as_str(), "eyebrow" | "eyelash" | "eyelid" | "ik" | "end" | "tip" | "target" | "pole"))
    {
        return None;
    }
    const HAIR_JP: &[&str] = &["髪", "前髪", "後髪", "横髪", "ツインテ", "ポニテ", "アホ毛"];
    const SKIRT_JP: &[&str] = &["スカート", "リボン", "マント", "フリル", "裾", "尻尾"];
    if HAIR_JP.iter().any(|k| raw.contains(k))
        || tokens.iter().any(|t| {
            matches!(
                t.as_str(),
                "hair" | "ponytail" | "twintail" | "bang" | "bangs" | "ahoge" | "braid"
            )
        })
        || lower.contains("hair")
    {
        return Some(true);
    }
    if SKIRT_JP.iter().any(|k| raw.contains(k))
        || tokens.iter().any(|t| {
            matches!(
                t.as_str(),
                "skirt" | "dress" | "ribbon" | "cape" | "cloth" | "frill" | "tail" | "piao"
            )
        })
        || lower.contains("skirt")
        || lower.contains("ribbon")
        || lower.contains("piao")
    {
        return Some(false);
    }
    None
}

fn push_secondary(slots: &mut [Option<usize>; MAX_SECONDARY_BONES], count: &mut u8, idx: usize) {
    let len = *count as usize;
    if len >= MAX_SECONDARY_BONES || slots[..len].contains(&Some(idx)) {
        return;
    }
    slots[len] = Some(idx);
    *count += 1;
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
    let joint_names: Vec<String> = old_joints
        .iter()
        .map(|&j| {
            doc.nodes()
                .nth(j)
                .and_then(|n| n.name().map(str::to_string))
                .unwrap_or_default()
        })
        .collect();
    let joint_set: HashSet<usize> = old_joints.iter().copied().collect();
    let mut keep: HashSet<usize> = HashSet::new();

    // 1. Always keep every matched primary humanoid bone + its joint ancestors first
    //    so fingers/twists/muscle helpers can never crowd out limbs or head.
    let pre_map = fuzzy_bone_map(&joint_names);
    let primary_indices: [Option<usize>; 19] = [
        pre_map.hips,
        pre_map.spine,
        pre_map.chest,
        pre_map.neck,
        pre_map.head,
        pre_map.shoulder_l,
        pre_map.shoulder_r,
        pre_map.arm_l,
        pre_map.arm_r,
        pre_map.forearm_l,
        pre_map.forearm_r,
        pre_map.hand_l,
        pre_map.hand_r,
        pre_map.leg_l,
        pre_map.leg_r,
        pre_map.shin_l,
        pre_map.shin_r,
        pre_map.foot_l,
        pre_map.foot_r,
    ];
    for pos in primary_indices.into_iter().flatten() {
        if let Some(&j) = old_joints.get(pos) {
            let mut cur = j;
            let mut guard = 0;
            while cur != usize::MAX && guard < 1024 && joint_set.contains(&cur) {
                keep.insert(cur);
                cur = parent[cur];
                guard += 1;
            }
        }
    }

    // Fallback to keyword match if the rig didn't map cleanly via fuzzy_bone_map.
    if keep.is_empty() {
        for (pos, &j) in old_joints.iter().enumerate() {
            if is_core_bone(&joint_names[pos]) {
                let mut cur = j;
                let mut guard = 0;
                while cur != usize::MAX && guard < 1024 && joint_set.contains(&cur) {
                    keep.insert(cur);
                    cur = parent[cur];
                    guard += 1;
                }
            }
        }
    }
    if keep.is_empty() {
        return old_joints[..MAX_JOINTS].to_vec();
    }

    // 2. Prioritize secondary flow root bones (hair / skirt / piao / ribbon) attached
    //    directly under a kept core bone, evenly balanced between skirt, hair, and piao.
    let mut skirt_roots = Vec::new();
    let mut hair_roots = Vec::new();
    let mut piao_roots = Vec::new();
    for (pos, &j) in old_joints.iter().enumerate() {
        if keep.contains(&j) {
            continue;
        }
        let nm = &joint_names[pos];
        if !is_secondary_flow_bone(nm) {
            continue;
        }
        let p = parent[j];
        if p == usize::MAX || !keep.contains(&p) {
            continue;
        }
        let l = nm.to_ascii_lowercase();
        if l.contains("skirt") || l.contains("dress") || nm.contains("スカート") {
            skirt_roots.push(j);
        } else if l.contains("hair") || l.contains("ponytail") || l.contains("twintail") || nm.contains("髪") {
            hair_roots.push(j);
        } else {
            piao_roots.push(j);
        }
    }
    for j in skirt_roots.into_iter().take(12) {
        if keep.len() >= MAX_JOINTS {
            break;
        }
        keep.insert(j);
    }
    for j in hair_roots.into_iter().take(16) {
        if keep.len() >= MAX_JOINTS {
            break;
        }
        keep.insert(j);
    }
    for j in piao_roots.into_iter().take(16) {
        if keep.len() >= MAX_JOINTS {
            break;
        }
        keep.insert(j);
    }
    // 3. Any remaining secondary flow bones (2nd-level chain joints under kept roots).
    let mut changed = true;
    while changed && keep.len() < MAX_JOINTS {
        changed = false;
        for (pos, &j) in old_joints.iter().enumerate() {
            if keep.len() >= MAX_JOINTS {
                break;
            }
            if keep.contains(&j) || !is_secondary_flow_bone(&joint_names[pos]) {
                continue;
            }
            let p = parent[j];
            if p != usize::MAX && keep.contains(&p) {
                keep.insert(j);
                changed = true;
            }
        }
    }
    // 4. Fill remaining slots with parents-then-children.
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Center,
    Left,
    Right,
}

fn tokenize_bone(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let chars: Vec<char> = raw.chars().collect();
    for i in 0..chars.len() {
        let c = chars[i];
        if c.is_ascii_alphanumeric() {
            let prev = if i > 0 { Some(chars[i - 1]) } else { None };
            let next = chars.get(i + 1).copied();
            let split_camel = !cur.is_empty()
                && c.is_ascii_uppercase()
                && (prev.is_some_and(|p| p.is_ascii_lowercase() || p.is_ascii_digit())
                    || (prev.is_some_and(|p| p.is_ascii_uppercase())
                        && next.is_some_and(|n| n.is_ascii_lowercase())));
            if split_camel {
                out.push(std::mem::take(&mut cur));
            }
            cur.push(c.to_ascii_lowercase());
        } else if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn detect_side(raw: &str, tokens: &[String]) -> Side {
    if raw.contains('左') {
        return Side::Left;
    }
    if raw.contains('右') {
        return Side::Right;
    }
    // Check explicit side tokens first (most reliable for Mixamo, VRM, Blender, MMD).
    let has_left_tok = tokens
        .iter()
        .any(|t| matches!(t.as_str(), "l" | "left" | "lft" | "hidari"));
    let has_right_tok = tokens
        .iter()
        .any(|t| matches!(t.as_str(), "r" | "right" | "rgt" | "migi"));
    if has_left_tok && !has_right_tok {
        return Side::Left;
    }
    if has_right_tok && !has_left_tok {
        return Side::Right;
    }
    let l = raw.to_ascii_lowercase();
    if l.starts_with("left") || l.contains(":left") || l.ends_with(".l") || l.ends_with("_l") {
        Side::Left
    } else if l.starts_with("right")
        || l.contains(":right")
        || l.ends_with(".r")
        || l.ends_with("_r")
    {
        Side::Right
    } else {
        Side::Center
    }
}

fn is_ignored_accessory_bone(raw: &str, tokens: &[String]) -> bool {
    const IGNORED_JP: &[&str] = &[
        "指", "つま先", "髪", "スカート", "目", "頬", "耳", "捩", "補助", "先", "ik",
        "親指", "人指", "中指", "薬指", "小指",
    ];
    let lower = raw.to_ascii_lowercase();
    if IGNORED_JP.iter().any(|k| raw.contains(k) || lower.contains(k)) {
        return true;
    }
    // Skip Bip001/UE/WuWa twist & corrective helper bones (e.g. `Bip001LForeTwist`,
    // `Bip001_L_Elbow_F`, `Bip001_R_Knee_B`, `Bip001_Leg_L_M`, `Bip001_L_Calf_0285`).
    if lower.contains("twist")
        || lower.contains("elbow_f")
        || lower.contains("elbow_b")
        || lower.contains("knee_f")
        || lower.contains("knee_b")
        || lower.contains("leg_l_m")
        || lower.contains("leg_l_f")
        || lower.contains("leg_l_b")
        || lower.contains("leg_r_m")
        || lower.contains("leg_r_f")
        || lower.contains("leg_r_b")
        || lower.contains("_l_calf")
        || lower.contains("_r_calf")
        || lower.contains("bone_chest")
    {
        return true;
    }
    tokens.iter().any(|t| {
        matches!(
            t.as_str(),
            "thumb"
                | "index"
                | "middle"
                | "ring"
                | "pinky"
                | "little"
                | "finger"
                | "fingers"
                | "toe"
                | "toes"
                | "hair"
                | "skirt"
                | "cape"
                | "ribbon"
                | "headwear"
                | "hat"
                | "helmet"
                | "ear"
                | "ears"
                | "eye"
                | "eyes"
                | "eyebrow"
                | "eyelid"
                | "cheek"
                | "jaw"
                | "tongue"
                | "twist"
                | "roll"
                | "ik"
                | "end"
                | "tip"
                | "target"
                | "pole"
        )
    })
}

fn set_if_better(slot: &mut Option<usize>, score: &mut u8, idx: usize, prio: u8) {
    if prio > *score {
        *slot = Some(idx);
        *score = prio;
    }
}

/// Fuzzy-maps humanoid bone names from Mixamo (`mixamorig:*`), VRM (`J_Bip_*` /
/// camelCase), Blender (`.L`/`.R`, `_L`/`_R`), and PMX/MMD (Japanese & romanized)
/// rigs onto a normalized `BoneMap`.
#[must_use]
pub fn fuzzy_bone_map(names: &[String]) -> BoneMap {
    let mut map = BoneMap::default();
    let mut sc_hips = 0u8;
    let mut sc_spine = 0u8;
    let mut sc_chest = 0u8;
    let mut sc_neck = 0u8;
    let mut sc_head = 0u8;
    let mut sc_shoulder_l = 0u8;
    let mut sc_shoulder_r = 0u8;
    let mut sc_arm_l = 0u8;
    let mut sc_arm_r = 0u8;
    let mut sc_forearm_l = 0u8;
    let mut sc_forearm_r = 0u8;
    let mut sc_hand_l = 0u8;
    let mut sc_hand_r = 0u8;
    let mut sc_leg_l = 0u8;
    let mut sc_leg_r = 0u8;
    let mut sc_shin_l = 0u8;
    let mut sc_shin_r = 0u8;
    let mut sc_foot_l = 0u8;
    let mut sc_foot_r = 0u8;

    let mut spine_candidates: Vec<(usize, String)> = Vec::new();

    for (i, name) in names.iter().enumerate() {
        let lower = name.to_ascii_lowercase();
        let tokens = tokenize_bone(name);
        // Capture secondary hair / skirt / ribbon bones for damped spring flow.
        match classify_secondary_bone(name, &tokens) {
            Some(true) => {
                push_secondary(&mut map.hair, &mut map.hair_count, i);
                continue;
            }
            Some(false) => {
                push_secondary(&mut map.skirt, &mut map.skirt_count, i);
                continue;
            }
            None => {}
        }
        if is_ignored_accessory_bone(name, &tokens) {
            continue;
        }
        let side = detect_side(name, &tokens);
        let has = |w: &str| tokens.iter().any(|t| t == w);
        let has_any = |ws: &[&str]| ws.iter().any(|w| has(w));
        let is_mixamo = lower.contains("mixamorig");

        // --- Core torso / head ---
        if has("hips") || has("pelvis") || lower.contains("lowerbody") || name.contains("下半身") {
            let p = if has("hips") || name.contains("下半身") { 10 } else { 8 };
            set_if_better(&mut map.hips, &mut sc_hips, i, p);
        } else if name.contains("腰") || has("koshi") {
            set_if_better(&mut map.hips, &mut sc_hips, i, 7);
        }

        if has("spine")
            || has("spine1")
            || has("spine2")
            || has("spine3")
            || has("upperbody")
            || has("upperbody2")
            || name.contains("上半身")
        {
            spine_candidates.push((i, lower.clone()));
            if name.contains("上半身2") || has("upperbody2") || has("spine2") || has("spine3") {
                set_if_better(&mut map.chest, &mut sc_chest, i, 9);
            } else if name.contains("上半身") || has("upperbody") || has("spine") {
                set_if_better(&mut map.spine, &mut sc_spine, i, 8);
            } else if has("spine1") {
                set_if_better(&mut map.spine, &mut sc_spine, i, 7);
                set_if_better(&mut map.chest, &mut sc_chest, i, 5);
            }
        }
        if (has("upper") && has("chest")) || has("upperchest") {
            set_if_better(&mut map.chest, &mut sc_chest, i, 12);
        } else if has("chest") || has("thorax") {
            set_if_better(&mut map.chest, &mut sc_chest, i, 10);
        }
        if has("neck") || has("kubi") || name.contains("首") && !name.contains("手首") && !name.contains("足首") {
            set_if_better(&mut map.neck, &mut sc_neck, i, 10);
        }
        if (has("head") || has("atama") || name.contains("頭")) && !lower.contains("headwear") {
            set_if_better(&mut map.head, &mut sc_head, i, 10);
        }

        // --- Shoulders / clavicles ---
        let is_shoulder = has_any(&["shoulder", "clavicle", "collar", "kata"]) || name.contains("肩");
        if is_shoulder {
            let p = if has("shoulder") || name.contains("肩") { 10 } else { 8 };
            match side {
                Side::Left => set_if_better(&mut map.shoulder_l, &mut sc_shoulder_l, i, p),
                Side::Right => set_if_better(&mut map.shoulder_r, &mut sc_shoulder_r, i, p),
                Side::Center => {}
            }
            continue;
        }

        // --- Hands / wrists ---
        let is_hand = has_any(&["hand", "wrist", "tekubi"])
            || name.contains("手首")
            || (name.contains("手") && !name.contains("手首"));
        if is_hand {
            let p = if has("hand") || name.contains("手首") { 10 } else { 8 };
            match side {
                Side::Left => set_if_better(&mut map.hand_l, &mut sc_hand_l, i, p),
                Side::Right => set_if_better(&mut map.hand_r, &mut sc_hand_r, i, p),
                Side::Center => {}
            }
            continue;
        }

        // --- Forearms / elbows (check before upper arm!) ---
        let is_forearm = has_any(&["forearm", "elbow", "hiji"])
            || (has("fore") && has("arm"))
            || (has("lower") && has("arm"))
            || lower.contains("forearm")
            || lower.contains("lowerarm")
            || name.contains("ひじ")
            || name.contains("肘");
        if is_forearm {
            let p = if has("forearm")
                || (has("fore") && has("arm"))
                || (has("lower") && has("arm"))
                || name.contains("ひじ")
                || name.contains("肘")
            {
                10
            } else {
                8
            };
            match side {
                Side::Left => set_if_better(&mut map.forearm_l, &mut sc_forearm_l, i, p),
                Side::Right => set_if_better(&mut map.forearm_r, &mut sc_forearm_r, i, p),
                Side::Center => {}
            }
            continue;
        }

        // --- Upper arms ---
        let is_upper_arm = (has("upper") && has("arm"))
            || has("upperarm")
            || has("bicep")
            || has("humerus")
            || has("arm")
            || has("ude")
            || name.contains("腕");
        if is_upper_arm {
            let p = if (has("upper") && has("arm")) || has("upperarm") || name.contains("腕") {
                10
            } else if has("bicep") || has("humerus") {
                9
            } else {
                7
            };
            match side {
                Side::Left => set_if_better(&mut map.arm_l, &mut sc_arm_l, i, p),
                Side::Right => set_if_better(&mut map.arm_r, &mut sc_arm_r, i, p),
                Side::Center => {}
            }
            continue;
        }

        // --- Feet / ankles (check before shin/thigh because 足首 contains 足!) ---
        let is_foot = has_any(&["foot", "ankle", "ashikubi"]) || name.contains("足首");
        if is_foot {
            let p = if has("foot") || name.contains("足首") { 10 } else { 8 };
            match side {
                Side::Left => set_if_better(&mut map.foot_l, &mut sc_foot_l, i, p),
                Side::Right => set_if_better(&mut map.foot_r, &mut sc_foot_r, i, p),
                Side::Center => {}
            }
            continue;
        }

        // --- Shins / lower legs / calves / knees (check before upper leg!) ---
        let is_shin = has_any(&["shin", "calf", "knee", "lowerleg", "tibia", "hiza"])
            || (has("lower") && has("leg"))
            || name.contains("ひざ")
            || name.contains("膝")
            || (is_mixamo && has("leg") && !has("up"));
        if is_shin {
            let p = if has_any(&["shin", "calf", "lowerleg", "tibia"])
                || (has("lower") && has("leg"))
                || name.contains("ひざ")
                || name.contains("膝")
                || (is_mixamo && has("leg"))
            {
                10
            } else {
                8
            };
            match side {
                Side::Left => set_if_better(&mut map.shin_l, &mut sc_shin_l, i, p),
                Side::Right => set_if_better(&mut map.shin_r, &mut sc_shin_r, i, p),
                Side::Center => {}
            }
            continue;
        }

        // --- Thighs / upper legs ---
        let is_upper_leg = has_any(&["thigh", "upleg", "upperleg", "femur", "ashi"])
            || (has("up") && has("leg"))
            || (has("upper") && has("leg"))
            || has("leg")
            || name.contains("足");
        if is_upper_leg {
            let p = if has_any(&["thigh", "upleg", "upperleg", "femur"])
                || (has("up") && has("leg"))
                || (has("upper") && has("leg"))
                || name.contains("足")
            {
                10
            } else {
                7
            };
            match side {
                Side::Left => set_if_better(&mut map.leg_l, &mut sc_leg_l, i, p),
                Side::Right => set_if_better(&mut map.leg_r, &mut sc_leg_r, i, p),
                Side::Center => {}
            }
        }
    }

    // Refine spine/chest if multiple spine bones were seen without explicit chest.
    if map.spine.is_none() {
        map.spine = spine_candidates.first().map(|(i, _)| *i);
    }
    if map.chest.is_none() {
        map.chest = spine_candidates
            .iter()
            .rev()
            .find(|(i, _)| Some(*i) != map.spine)
            .map(|(i, _)| *i)
            .or(map.spine);
    }

    // Fallback skeleton layout ONLY for truly unnamed / non-standard rigs
    // where zero humanoid names matched at all.
    let any_matched = map.hips.is_some()
        || map.spine.is_some()
        || map.chest.is_some()
        || map.neck.is_some()
        || map.head.is_some()
        || map.arm_l.is_some()
        || map.arm_r.is_some()
        || map.leg_l.is_some()
        || map.leg_r.is_some();
    let n = names.len();
    if !any_matched && n > 0 {
        map.hips = Some(0);
        map.spine = Some(n / 4);
        map.chest = Some(n / 3);
        map.head = Some(n.saturating_sub(1));
        map.arm_l = Some((n / 3 + 1).min(n - 1));
        map.arm_r = Some((n / 3 + 2).min(n - 1));
        map.leg_l = Some((n / 2).min(n - 1));
        map.leg_r = Some((n / 2 + 1).min(n - 1));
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
    let node_locals: Vec<Mat4> = doc
        .nodes()
        .map(|n| Mat4::from_cols_array_2d(&n.transform().matrix()))
        .collect();
    let mut joint_names = Vec::with_capacity(kept_old.len());
    let mut joint_nodes = Vec::with_capacity(kept_old.len());
    let mut joint_prefix = Vec::with_capacity(kept_old.len());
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
    let old_node_to_skin_pos: HashMap<usize, usize> = old_joints
        .iter()
        .enumerate()
        .map(|(pos, &node)| (node, pos))
        .collect();
    for &old in &kept_old {
        let node = doc.nodes().nth(old).ok_or_else(|| "joint node missing".to_string())?;
        joint_names.push(node.name().unwrap_or("").to_string());
        joint_nodes.push(old);
        rest_local.push(node_locals[old]);
        // glTF inverseBindMatrices are indexed by skin joint order, not node index.
        let ibm_idx = old_node_to_skin_pos.get(&old).copied().unwrap_or(usize::MAX);
        inverse_bind.push(ibm_all.get(ibm_idx).copied().unwrap_or(Mat4::IDENTITY));
        // Nearest kept joint ancestor, accumulating any skipped / root non-joint
        // ancestor transforms (e.g. Sketchfab_model axis flip + Chisa.fbx 0.01 scale).
        let mut p = node_parent[old];
        let mut guard = 0usize;
        let mut parent_new = -1i32;
        let mut inter_chain: Vec<usize> = Vec::new();
        while p != usize::MAX && guard < 1024 {
            if let Some(&np) = old_to_new.get(&p) {
                parent_new = np as i32;
                break;
            }
            inter_chain.push(p);
            p = node_parent[p];
            guard += 1;
        }
        let mut prefix = Mat4::IDENTITY;
        for &anc in inter_chain.iter().rev() {
            prefix *= node_locals[anc];
        }
        joint_prefix.push(prefix);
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
                    let mut used = 0usize;
                    for k in 0..4 {
                        let w = weights.get(i).map_or(0.0, |ww| ww[k]).max(0.0);
                        if w <= 0.0 {
                            continue;
                        }
                        // glTF JOINTS_0 indexes into `skin.joints()`, NOT raw node indices.
                        let old_node = old_joints
                            .get(jold[k] as usize)
                            .copied()
                            .unwrap_or(usize::MAX);
                        // Extra bone remapped to nearest kept ancestor joint.
                        let new_idx = old_to_new.get(&old_node).copied().unwrap_or_else(|| {
                            let mut cur = old_node;
                            let mut guard = 0usize;
                            while cur != usize::MAX && guard < 1024 {
                                if let Some(&idx) = old_to_new.get(&cur) {
                                    return idx;
                                }
                                cur = node_parent.get(cur).copied().unwrap_or(usize::MAX);
                                guard += 1;
                            }
                            0
                        }) as u32;
                        if let Some(pos) = (0..used).find(|&u| mapped[u] == new_idx) {
                            wt[pos] += w;
                        } else if used < 4 {
                            mapped[used] = new_idx;
                            wt[used] = w;
                            used += 1;
                        }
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
            let node_index = target.node().index();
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
        joint_prefix,
        rest_local,
        inverse_bind,
        joint_names,
        clips,
        has_skin,
        bone_map,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| (*n).to_string()).collect()
    }

    #[test]
    fn bone_map_matches_mixamo_names() {
        let names = s(&[
            "mixamorig:Hips",
            "mixamorig:Spine",
            "mixamorig:Spine1",
            "mixamorig:Spine2",
            "mixamorig:Neck",
            "mixamorig:Head",
            "mixamorig:LeftShoulder",
            "mixamorig:LeftArm",
            "mixamorig:LeftForeArm",
            "mixamorig:LeftHand",
            "mixamorig:LeftHandThumb1",
            "mixamorig:LeftHandIndex1",
            "mixamorig:RightShoulder",
            "mixamorig:RightArm",
            "mixamorig:RightForeArm",
            "mixamorig:RightHand",
            "mixamorig:LeftUpLeg",
            "mixamorig:LeftLeg",
            "mixamorig:LeftFoot",
            "mixamorig:LeftToeBase",
            "mixamorig:RightUpLeg",
            "mixamorig:RightLeg",
            "mixamorig:RightFoot",
        ]);
        let m = fuzzy_bone_map(&names);
        assert_eq!(m.hips, Some(0));
        assert_eq!(m.spine, Some(1));
        assert_eq!(m.chest, Some(3));
        assert_eq!(m.neck, Some(4));
        assert_eq!(m.head, Some(5));
        assert_eq!(m.shoulder_l, Some(6));
        assert_eq!(m.arm_l, Some(7));
        assert_eq!(m.forearm_l, Some(8));
        assert_eq!(m.hand_l, Some(9));
        assert_eq!(m.shoulder_r, Some(12));
        assert_eq!(m.arm_r, Some(13));
        assert_eq!(m.forearm_r, Some(14));
        assert_eq!(m.hand_r, Some(15));
        assert_eq!(m.leg_l, Some(16));
        assert_eq!(m.shin_l, Some(17));
        assert_eq!(m.foot_l, Some(18));
        assert_eq!(m.leg_r, Some(20));
        assert_eq!(m.shin_r, Some(21));
        assert_eq!(m.foot_r, Some(22));
    }

    #[test]
    fn bone_map_matches_vrm_names() {
        let names = s(&[
            "J_Bip_C_Hips",
            "J_Bip_C_Spine",
            "J_Bip_C_Chest",
            "J_Bip_C_UpperChest",
            "J_Bip_C_Neck",
            "J_Bip_C_Head",
            "J_Bip_L_Shoulder",
            "J_Bip_L_UpperArm",
            "J_Bip_L_LowerArm",
            "J_Bip_L_Hand",
            "J_Bip_R_Shoulder",
            "J_Bip_R_UpperArm",
            "J_Bip_R_LowerArm",
            "J_Bip_R_Hand",
            "J_Bip_L_UpperLeg",
            "J_Bip_L_LowerLeg",
            "J_Bip_L_Foot",
            "J_Bip_R_UpperLeg",
            "J_Bip_R_LowerLeg",
            "J_Bip_R_Foot",
            "J_Sec_Hair1_01",
            "J_Sec_Skirt_L_01",
        ]);
        let m = fuzzy_bone_map(&names);
        assert_eq!(m.hips, Some(0));
        assert_eq!(m.spine, Some(1));
        assert_eq!(m.chest, Some(3));
        assert_eq!(m.neck, Some(4));
        assert_eq!(m.head, Some(5));
        assert_eq!(m.shoulder_l, Some(6));
        assert_eq!(m.arm_l, Some(7));
        assert_eq!(m.forearm_l, Some(8));
        assert_eq!(m.hand_l, Some(9));
        assert_eq!(m.shoulder_r, Some(10));
        assert_eq!(m.arm_r, Some(11));
        assert_eq!(m.forearm_r, Some(12));
        assert_eq!(m.hand_r, Some(13));
        assert_eq!(m.leg_l, Some(14));
        assert_eq!(m.shin_l, Some(15));
        assert_eq!(m.foot_l, Some(16));
        assert_eq!(m.leg_r, Some(17));
        assert_eq!(m.shin_r, Some(18));
        assert_eq!(m.foot_r, Some(19));
    }

    #[test]
    fn bone_map_matches_blender_and_camel_case_names() {
        let names = s(&[
            "pelvis",
            "spine",
            "chest",
            "neck",
            "head",
            "DEF-shoulder.L",
            "DEF-upper_arm.L",
            "DEF-forearm.L",
            "DEF-hand.L",
            "shoulder_R",
            "upper_arm_R",
            "forearm_R",
            "wrist_R",
            "thigh.L",
            "shin.L",
            "foot.L",
            "thigh_R",
            "calf_R",
            "ankle_R",
            "finger_index.L",
            "foot_IK.R",
        ]);
        let m = fuzzy_bone_map(&names);
        assert_eq!(m.hips, Some(0));
        assert_eq!(m.spine, Some(1));
        assert_eq!(m.chest, Some(2));
        assert_eq!(m.neck, Some(3));
        assert_eq!(m.head, Some(4));
        assert_eq!(m.shoulder_l, Some(5));
        assert_eq!(m.arm_l, Some(6));
        assert_eq!(m.forearm_l, Some(7));
        assert_eq!(m.hand_l, Some(8));
        assert_eq!(m.shoulder_r, Some(9));
        assert_eq!(m.arm_r, Some(10));
        assert_eq!(m.forearm_r, Some(11));
        assert_eq!(m.hand_r, Some(12));
        assert_eq!(m.leg_l, Some(13));
        assert_eq!(m.shin_l, Some(14));
        assert_eq!(m.foot_l, Some(15));
        assert_eq!(m.leg_r, Some(16));
        assert_eq!(m.shin_r, Some(17));
        assert_eq!(m.foot_r, Some(18));
    }

    #[test]
    fn bone_map_matches_pmx_mmd_japanese_names() {
        let names = s(&[
            "下半身",
            "上半身",
            "上半身2",
            "首",
            "頭",
            "左肩",
            "左腕",
            "左ひじ",
            "左手首",
            "右肩",
            "右腕",
            "右肘",
            "右手首",
            "左足",
            "左ひざ",
            "左足首",
            "右足",
            "右膝",
            "右足首",
            "左足IK",
            "左腕捩",
            "左人指１",
        ]);
        let m = fuzzy_bone_map(&names);
        assert_eq!(m.hips, Some(0));
        assert_eq!(m.spine, Some(1));
        assert_eq!(m.chest, Some(2));
        assert_eq!(m.neck, Some(3));
        assert_eq!(m.head, Some(4));
        assert_eq!(m.shoulder_l, Some(5));
        assert_eq!(m.arm_l, Some(6));
        assert_eq!(m.forearm_l, Some(7));
        assert_eq!(m.hand_l, Some(8));
        assert_eq!(m.shoulder_r, Some(9));
        assert_eq!(m.arm_r, Some(10));
        assert_eq!(m.forearm_r, Some(11));
        assert_eq!(m.hand_r, Some(12));
        assert_eq!(m.leg_l, Some(13));
        assert_eq!(m.shin_l, Some(14));
        assert_eq!(m.foot_l, Some(15));
        assert_eq!(m.leg_r, Some(16));
        assert_eq!(m.shin_r, Some(17));
        assert_eq!(m.foot_r, Some(18));
    }

    #[test]
    fn unnamed_rig_uses_fallback_without_hijacking_named_missing_bones() {
        let unnamed = s(&["b0", "b1", "b2", "b3", "b4", "b5", "b6", "b7"]);
        let mu = fuzzy_bone_map(&unnamed);
        assert_eq!(mu.hips, Some(0));
        assert_eq!(mu.head, Some(7));
        assert!(mu.forearm_l.is_none());
        assert!(mu.hand_l.is_none());

        let partial = s(&["Hips", "Hair_01", "Hair_02", "Skirt_01"]);
        let mp = fuzzy_bone_map(&partial);
        assert_eq!(mp.hips, Some(0));
        assert!(mp.arm_l.is_none());
        assert!(mp.forearm_l.is_none());
        assert!(mp.hand_l.is_none());
        assert_eq!(mp.hair_bones(), &[Some(1), Some(2)]);
        assert_eq!(mp.skirt_bones(), &[Some(3)]);
    }

    #[test]
    fn bone_map_collects_hair_and_skirt_secondary_bones() {
        let names = s(&[
            "J_Bip_C_Hips",
            "J_Bip_C_Head",
            "J_Sec_Hair1_01",
            "J_Sec_Hair2_01",
            "Ponytail.L",
            "eyebrow.L",
            "hair_IK",
            "J_Sec_Skirt_L_01",
            "ribbon.R",
            "スカート_前",
            "前髪",
        ]);
        let m = fuzzy_bone_map(&names);
        assert_eq!(m.hips, Some(0));
        assert_eq!(m.head, Some(1));
        assert_eq!(m.hair_bones(), &[Some(2), Some(3), Some(4), Some(10)]);
        assert_eq!(m.skirt_bones(), &[Some(7), Some(8), Some(9)]);
        assert!(m.has_secondary_flow());
    }

    #[test]
    fn bone_map_matches_bip001_numbered_and_piao_names() {
        let names = s(&[
            "Bip001_04",
            "Bip001Pelvis_0115",
            "Bip001Spine_0223",
            "Bip001Spine1_0310",
            "Bip001Spine2_0321",
            "Bip001LClavicle_067",
            "Bip001LUpperArm_068",
            "Bip001LForearm_069",
            "Bip001LHand_070",
            "Bip001LForeTwist_088",
            "Bip001_L_Elbow_F_091",
            "Bip001RClavicle_0119",
            "Bip001RUpperArm_0120",
            "Bip001RForearm_0121",
            "Bip001RHand_0122",
            "Bip001Neck_0332",
            "Bip001Head_0343",
            "Bip001LThigh_0278",
            "Bip001LCalf_0280",
            "Bip001LFoot_0281",
            "Bip001_L_Calf_0285",
            "Bip001_Leg_L_M_0289",
            "Bip001RThigh_0293",
            "Bip001RCalf_0294",
            "Bip001RFoot_0295",
            "Bone_Skirt021_L_0243",
            "Bone_Piao026_R_0240",
            "Bone_Hair001_M_093",
        ]);
        let m = fuzzy_bone_map(&names);
        assert_eq!(m.hips, Some(1));
        assert_eq!(m.spine, Some(2));
        assert_eq!(m.chest, Some(4));
        assert_eq!(m.shoulder_l, Some(5));
        assert_eq!(m.arm_l, Some(6));
        assert_eq!(m.forearm_l, Some(7));
        assert_eq!(m.hand_l, Some(8));
        assert_eq!(m.shoulder_r, Some(11));
        assert_eq!(m.arm_r, Some(12));
        assert_eq!(m.forearm_r, Some(13));
        assert_eq!(m.hand_r, Some(14));
        assert_eq!(m.neck, Some(15));
        assert_eq!(m.head, Some(16));
        assert_eq!(m.leg_l, Some(17));
        assert_eq!(m.shin_l, Some(18));
        assert_eq!(m.foot_l, Some(19));
        assert_eq!(m.leg_r, Some(22));
        assert_eq!(m.shin_r, Some(23));
        assert_eq!(m.foot_r, Some(24));
        assert_eq!(m.hair_bones(), &[Some(27)]);
        assert_eq!(m.skirt_bones(), &[Some(25), Some(26)]);
    }

    #[test]
    fn real_rigged_chisa_glb_loads_cleanly_when_present() {
        use crate::glb_models::anim::{
            AnimInput, Gesture, SecondaryFlowState, sample_joint_matrices_with_flow,
            step_secondary_flow,
        };
        let path = std::path::Path::new("/tmp/chisa-check/chisa_alt.glb");
        if !path.exists() {
            return;
        }
        let bytes = std::fs::read(path).expect("read chisa_alt.glb");
        let model = parse_glb(&bytes).expect("parse chisa_alt.glb");
        assert!(model.has_skin);
        assert!(model.joint_count() <= MAX_JOINTS);
        assert!(model.joint_count() > 30);
        let b = model.bone_map;
        let name_of = |o: Option<usize>| o.map(|i| model.joint_names[i].as_str()).unwrap_or("NONE");
        eprintln!(
            "CHISA joints={} verts={} tris={} tex={}x{} hair={} skirt={}",
            model.joint_count(),
            model.vertices.len(),
            model.triangle_count(),
            model.texture.width,
            model.texture.height,
            b.hair_count,
            b.skirt_count
        );
        eprintln!(
            "BONES hips={} spine={} chest={} neck={} head={} shL={} armL={} foreL={} handL={} shR={} armR={} foreR={} handR={} legL={} shinL={} footL={} legR={} shinR={} footR={}",
            name_of(b.hips),
            name_of(b.spine),
            name_of(b.chest),
            name_of(b.neck),
            name_of(b.head),
            name_of(b.shoulder_l),
            name_of(b.arm_l),
            name_of(b.forearm_l),
            name_of(b.hand_l),
            name_of(b.shoulder_r),
            name_of(b.arm_r),
            name_of(b.forearm_r),
            name_of(b.hand_r),
            name_of(b.leg_l),
            name_of(b.shin_l),
            name_of(b.foot_l),
            name_of(b.leg_r),
            name_of(b.shin_r),
            name_of(b.foot_r),
        );
        for (slot, label) in [
            (b.hips, "hips"),
            (b.spine, "spine"),
            (b.chest, "chest"),
            (b.neck, "neck"),
            (b.head, "head"),
            (b.shoulder_l, "shoulder_l"),
            (b.arm_l, "arm_l"),
            (b.forearm_l, "forearm_l"),
            (b.hand_l, "hand_l"),
            (b.shoulder_r, "shoulder_r"),
            (b.arm_r, "arm_r"),
            (b.forearm_r, "forearm_r"),
            (b.hand_r, "hand_r"),
            (b.leg_l, "leg_l"),
            (b.shin_l, "shin_l"),
            (b.foot_l, "foot_l"),
            (b.leg_r, "leg_r"),
            (b.shin_r, "shin_r"),
            (b.foot_r, "foot_r"),
        ] {
            assert!(slot.is_some(), "missing core bone {label}");
        }
        assert!(b.hair_count > 0, "expected hair secondary bones");
        assert!(b.skirt_count > 0, "expected skirt/piao secondary bones");

        // Verify vertex joint indices & weights are strictly valid and normalized.
        let jc = model.joint_count() as u32;
        let mut bad_idx = 0usize;
        let mut bad_wt = 0usize;
        for v in &model.vertices {
            let sum: f32 = v.weights.iter().sum();
            if (sum - 1.0).abs() > 1e-3 || !sum.is_finite() {
                bad_wt += 1;
            }
            if v.joints.iter().any(|&j| j >= jc) {
                bad_idx += 1;
            }
        }
        assert_eq!(bad_idx, 0, "out-of-range joint index");
        assert_eq!(bad_wt, 0, "unnormalized vertex weight");

        // Verify secondary flow + all gestures produce finite matrices.
        let mut flow = SecondaryFlowState::default();
        for g in [
            Gesture::None,
            Gesture::Wave,
            Gesture::Point,
            Gesture::Guard,
            Gesture::Surrender,
            Gesture::Clap,
            Gesture::HighFive,
            Gesture::Nod,
            Gesture::ShakeHead,
            Gesture::PunchL,
            Gesture::PunchR,
            Gesture::Bow,
            Gesture::Cheer,
            Gesture::Think,
        ] {
            let input = AnimInput {
                speed: 3.0,
                turn_rate: 90.0,
                gesture: g,
                gesture_time: 0.25,
                time: 0.5,
                ..Default::default()
            };
            step_secondary_flow(&mut flow, &input);
            let mats = sample_joint_matrices_with_flow(&model, &input, Some(&flow));
            assert_eq!(mats.len(), model.joint_count());
            assert!(mats.iter().all(Mat4::is_finite), "non-finite matrix for {g:?}");
        }
    }
}
