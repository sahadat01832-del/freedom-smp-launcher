//! Phase 4 `P4-402`: AO/light-aware greedy merging of solid and cutout quads.
//!
//! The mesher emits model quads one block at a time. This pass finds
//! axis-aligned, integer-grid, full-sprite solid/cutout quads that share the
//! same layer, face direction, light and colour, then merges touching cells
//! into the largest rectangles it can. It never merges translucent quads
//! (they live in `SectionMesh::translucent`) and it skips any quad whose UVs
//! do not cover the whole `[0, 1]` sprite, so crossed plants, sub-sprites and
//! other non-tiling models are untouched.
//!
//! A merged quad keeps the vertex colour and light of the cells it replaces,
//! so lighting cannot change by even one fixed-point step. Its UVs are stored
//! in blocks (the distant-terrain `TerrainVertex::tiled` encoding) and its
//! colour's high alpha nibble is set to 14 so `terrain.wgsl` decodes them as
//! tiled UVs and repeats the sprite once per block.
use super::{TerrainVertex, UV_STEPS};
use std::collections::HashMap;

/// High alpha nibble marking a section quad whose UVs are in blocks (`* 32`).
pub const GREEDY_ALPHA_MARK: u32 = 0xE;
const GREEDY_MASK: u32 = 0xF000_0000;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    /// Normal axis: 0 = x, 1 = y, 2 = z.
    axis: u8,
    /// Face side along the normal axis.
    positive: u8,
    plane: i16,
    layer: u16,
    color: u32,
    light: u16,
    /// Corner offsets in the plane's U and V axes (0 or 1), in quad vertex order.
    rel_a: [u8; 4],
    rel_b: [u8; 4],
    /// 1 when U runs along `plane_axes(axis).1` and V along `.0`.
    /// X-facing faces (East/West) lay U along Z and V along Y, the opposite
    /// order of the Y/Z-facing ones, so the two orders must not be mixed.
    swap: u8,
    /// UV corner bits: bit 0 = u is 1, bit 1 = v is 1.
    uv_bits: [u8; 4],
}

#[derive(Default)]
struct Grid {
    cells: [[bool; 16]; 16],
}

fn near_int(v: f32) -> bool {
    (v - v.round()).abs() < 1e-4
}

fn plane_axes(axis: usize) -> (usize, usize) {
    match axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    }
}

/// The plane axes in U, V order for a key.
fn uv_axes(axis: usize, swap: u8) -> (usize, usize) {
    let (a, b) = plane_axes(axis);
    if swap != 0 { (b, a) } else { (a, b) }
}

fn decode_quad(quad: &[TerrainVertex]) -> Option<(Key, [i32; 2], u32, u32)> {
    let [v0, v1, v2, v3] = [quad[0], quad[1], quad[2], quad[3]];
    let verts = [v0, v1, v2, v3];
    // A merged quad is already marked and does not merge again. Fluid quads
    // carry face + fluid marker in the high alpha nibble (`FLUID_FACE_BITS`,
    // 8..=13): never merge them, so that marker survives untouched.
    let high = v0.color >> 28;
    if (8..=14).contains(&high) {
        return None;
    }
    // Uniform colour, light and layer: keeps AO/light seams impossible.
    for v in &verts[1..] {
        if v.color != v0.color || v.light != v0.light || v.layer != v0.layer {
            return None;
        }
    }
    // A full [0, 1] sprite only: skips sub-sprites and non-tiling models.
    let mut u_bits = 0u8;
    let mut v_bits = 0u8;
    let mut uv_bits = [0u8; 4];
    for (i, v) in verts.iter().enumerate() {
        let [u, w] = [v.uv[0], v.uv[1]];
        let ub = match u {
            0 => 0u8,
            x if x == UV_STEPS as u16 => 1,
            _ => return None,
        };
        let vb = match w {
            0 => 0u8,
            x if x == UV_STEPS as u16 => 1,
            _ => return None,
        };
        u_bits |= 1 << ub;
        v_bits |= 1 << vb;
        uv_bits[i] = ub | (vb << 1);
    }
    if u_bits != 3 || v_bits != 3 {
        return None;
    }
    // All four UV corners must be distinct (0,0), (1,0), (0,1), (1,1).
    let mut seen = 0u8;
    for b in uv_bits {
        seen |= 1 << b;
    }
    if seen != 0x0F {
        return None;
    }
    let pos = |i: usize| verts[i].pos;
    // Find the constant axis (all four positions equal there).
    let mut axis = None;
    for a in 0..3 {
        let p = pos(0)[a];
        if verts.iter().all(|v| (v.pos[a] - p).abs() < 1e-4) && near_int(p) {
            axis = Some(a);
            break;
        }
    }
    let axis = axis?;
    let (a0, b0) = plane_axes(axis);
    let min_a = verts.iter().map(|v| v.pos[a0]).fold(f32::INFINITY, f32::min);
    let max_a = verts.iter().map(|v| v.pos[a0]).fold(f32::NEG_INFINITY, f32::max);
    let min_b = verts.iter().map(|v| v.pos[b0]).fold(f32::INFINITY, f32::min);
    let max_b = verts.iter().map(|v| v.pos[b0]).fold(f32::NEG_INFINITY, f32::max);
    if (max_a - min_a - 1.0).abs() > 1e-4 || (max_b - min_b - 1.0).abs() > 1e-4 {
        return None;
    }
    if !near_int(min_a) || !near_int(min_b) {
        return None;
    }
    let ia0 = min_a.round() as i32;
    let ib0 = min_b.round() as i32;
    if !(0..16).contains(&ia0) || !(0..16).contains(&ib0) {
        return None;
    }
    let mut rel_a0 = [0u8; 4];
    let mut rel_b0 = [0u8; 4];
    for (i, v) in verts.iter().enumerate() {
        let ra = (v.pos[a0] - min_a).round();
        let rb = (v.pos[b0] - min_b).round();
        if !(0.0..=1.0).contains(&ra) || !(0.0..=1.0).contains(&rb) {
            return None;
        }
        rel_a0[i] = ra as u8;
        rel_b0[i] = rb as u8;
    }
    // Which plane axis carries U: `terrain_uv` samples U along the first axis
    // and V along the second. X-facing faces have U along Z and V along Y, so
    // keep the axes in U, V order or the merged sprite comes out stretched.
    let (mut u_along_a, mut u_along_b) = (0i32, 0i32);
    for i in 0..4 {
        for j in 0..4 {
            let da = i32::from(rel_a0[i]) - i32::from(rel_a0[j]);
            let db = i32::from(rel_b0[i]) - i32::from(rel_b0[j]);
            let du = i32::from(uv_bits[i] & 1) - i32::from(uv_bits[j] & 1);
            if da.abs() == 1 && db == 0 {
                u_along_a += du.abs();
            }
            if db.abs() == 1 && da == 0 {
                u_along_b += du.abs();
            }
        }
    }
    let swap = u_along_b > u_along_a;
    let (ia, ib) = if swap { (ib0, ia0) } else { (ia0, ib0) };
    let (rel_a, rel_b) = if swap {
        (rel_b0, rel_a0)
    } else {
        (rel_a0, rel_b0)
    };
    // Mirrored or rotated faces do not follow the plane axes: skip them.
    for i in 0..4 {
        if (uv_bits[i] & 1) != rel_a[i] || ((uv_bits[i] >> 1) & 1) != rel_b[i] {
            return None;
        }
    }
    // Face side from the quad winding: cross(v1-v0, v3-v0).
    let e1 = [
        pos(1)[0] - pos(0)[0],
        pos(1)[1] - pos(0)[1],
        pos(1)[2] - pos(0)[2],
    ];
    let e2 = [
        pos(3)[0] - pos(0)[0],
        pos(3)[1] - pos(0)[1],
        pos(3)[2] - pos(0)[2],
    ];
    let cross = [
        e1[1] * e2[2] - e1[2] * e2[1],
        e1[2] * e2[0] - e1[0] * e2[2],
        e1[0] * e2[1] - e1[1] * e2[0],
    ];
    let positive = u8::from(cross[axis] >= 0.0);
    let key = Key {
        axis: axis as u8,
        positive,
        plane: pos(0)[axis].round() as i16,
        layer: v0.layer,
        color: v0.color,
        light: v0.light,
        rel_a,
        rel_b,
        swap: u8::from(swap),
        uv_bits,
    };
    Some((key, [ia, ib], v0.color, v0.layer as u32))
}

/// Merge a section's solid/cutout quad list. Vertices are groups of four.
/// Returns the number of quads before and after the merge.
pub fn merge_solid(solid: &mut Vec<TerrainVertex>) -> (usize, usize) {
    if solid.len() < 8 || solid.len() % 4 != 0 {
        return (solid.len() / 4, solid.len() / 4);
    }
    let quads_before = solid.len() / 4;
    let mut groups: HashMap<Key, Grid> = HashMap::new();
    // Original vertices per (key, cell) so unmerged cells stay bit-exact.
    let mut originals: Vec<Option<[TerrainVertex; 4]>> = vec![None; quads_before];
    let mut order: Vec<(Key, [i32; 2], usize)> = Vec::new();
    // Every quad that cannot be greedy-merged (AO-shaded, non-cube, sub-sprite,
    // rotated, already marked, or duplicate cell) must survive untouched.
    let mut passthrough: Vec<[TerrainVertex; 4]> = Vec::new();
    for (qi, quad) in solid.chunks_exact(4).enumerate() {
        let qv = [quad[0], quad[1], quad[2], quad[3]];
        if let Some((key, cell, _, _)) = decode_quad(quad) {
            let grid = groups.entry(key).or_default();
            if grid.cells[cell[1] as usize][cell[0] as usize] {
                passthrough.push(qv);
                continue;
            }
            grid.cells[cell[1] as usize][cell[0] as usize] = true;
            originals[qi] = Some(qv);
            order.push((key, cell, qi));
        } else {
            passthrough.push(qv);
        }
    }
    if groups.is_empty() {
        return (quads_before, quads_before);
    }
    // Gather each group's grid and greedy-rectangle it.
    let mut merged_quads: Vec<[TerrainVertex; 4]> =
        Vec::with_capacity(quads_before);
    let mut kept_cells: HashMap<(Key, [i32; 2]), [TerrainVertex; 4]> = HashMap::new();
    for (key, cell, qi) in order {
        kept_cells.insert((key, cell), originals[qi].unwrap());
    }
    let mut keys: Vec<Key> = groups.keys().copied().collect();
    keys.sort_by_key(|k| {
        (
            k.axis,
            k.plane,
            k.positive,
            k.layer,
            k.light,
            k.color,
            k.rel_a,
            k.rel_b,
            k.swap,
            k.uv_bits,
        )
    });
    for key in keys {
        let grid = &groups[&key];
        let mut used = [[false; 16]; 16];
        let (a, b) = uv_axes(key.axis as usize, key.swap);
        for j in 0..16 {
            for i in 0..16 {
                if !grid.cells[j][i] || used[j][i] {
                    continue;
                }
                // Extend along the first plane axis.
                let mut w = 0;
                while i + w < 16 && grid.cells[j][i + w] && !used[j][i + w] {
                    w += 1;
                }
                // Extend the whole strip along the second plane axis.
                let mut h = 1;
                'height: while j + h < 16 {
                    for x in i..i + w {
                        if !grid.cells[j + h][x] || used[j + h][x] {
                            break 'height;
                        }
                    }
                    h += 1;
                }
                for y in j..j + h {
                    for x in i..i + w {
                        used[y][x] = true;
                    }
                }
                if w == 1 && h == 1 {
                    let orig = kept_cells[&(key, [i as i32, j as i32])];
                    merged_quads.push(orig);
                    continue;
                }
                // Rebuild the rectangle from its template. The plane axes are
                // unit-grid coordinates; the normal axis stays at `plane`.
                let mut out = [TerrainVertex::new([0.0; 3], [0.0; 2], 0, 0, 0); 4];
                let marked = (key.color & !GREEDY_MASK) | (GREEDY_ALPHA_MARK << 28);
                for c in 0..4 {
                    let mut p = [0.0f32; 3];
                    p[key.axis as usize] = f32::from(key.plane);
                    p[a] = (i as f32) + f32::from(key.rel_a[c]) * w as f32;
                    p[b] = (j as f32) + f32::from(key.rel_b[c]) * h as f32;
                    let uv = [
                        (key.uv_bits[c] & 1) as f32 * w as f32,
                        ((key.uv_bits[c] >> 1) & 1) as f32 * h as f32,
                    ];
                    out[c] = TerrainVertex::tiled(p, uv, key.layer, marked, key.light);
                }
                merged_quads.push(out);
            }
        }
    }
    let after = merged_quads.len() + passthrough.len();
    solid.clear();
    for q in merged_quads {
        solid.extend_from_slice(&q);
    }
    for q in passthrough {
        solid.extend_from_slice(&q);
    }
    (quads_before, after)
}

/// Merge in place only when the Phase 4 flag is enabled.
pub fn maybe_merge(solid: &mut Vec<TerrainVertex>) {
    if crate::memory_governor::flags().greedy_mesh {
        let _ = merge_solid(solid);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn quad(origin: [f32; 3], layer: u16, color: u32, light: u16) -> [TerrainVertex; 4] {
        let [x, y, z] = origin;
        // Unit face in +Y at height y, corners in UV order (0,0),(1,0),(1,1),(0,1).
        let pos = [
            [x, y, z],
            [x + 1.0, y, z],
            [x + 1.0, y, z + 1.0],
            [x, y, z + 1.0],
        ];
        let uv = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        std::array::from_fn(|i| TerrainVertex::new(pos[i], uv[i], layer, color, light))
    }

    /// Builds an open 8x8 flat grass top: 64 full-sprite faces with identical
    /// flat sky light and tint.
    fn flat_plane() -> Vec<TerrainVertex> {
        let mut out = Vec::new();
        for z in 0..8 {
            for x in 0..8 {
                out.extend_from_slice(&quad(
                    [x as f32, 8.0, z as f32],
                    5,
                    0xFF80_C040,
                    0xF000,
                ));
            }
        }
        out
    }

    #[test]
    fn golden_open_plane_drops_at_least_35_percent_of_quads() {
        let mut solid = flat_plane();
        let (before, after) = merge_solid(&mut solid);
        assert_eq!(before, 64);
        assert!(after <= before * 65 / 100, "before={before} after={after}");
        // 8x8 homogeneous top merges into a single greedy rectangle.
        assert_eq!(after, 1);
        assert_eq!(solid.len(), 4);
        assert!(
            solid.iter().any(|v| v.uv.iter().any(|c| *c >= 32 * 8)),
            "tiled uv expected"
        );
        for v in &solid {
            assert_eq!((v.color >> 24) & 0xF0, 0xE0);
            assert_eq!(v.color & 0x0FFF_FFFF, 0xFF80_C040 & 0x0FFF_FFFF);
            assert_eq!(v.light, 0xF000);
            assert_eq!(v.layer, 5);
        }
        // Corners cover the same 8x8 plane.
        let xs: Vec<f32> = solid.iter().map(|v| v.pos[0]).collect();
        let zs: Vec<f32> = solid.iter().map(|v| v.pos[2]).collect();
        assert_eq!(xs.iter().cloned().fold(f32::INFINITY, f32::min), 0.0);
        assert_eq!(xs.iter().cloned().fold(f32::NEG_INFINITY, f32::max), 8.0);
        assert_eq!(zs.iter().cloned().fold(f32::INFINITY, f32::min), 0.0);
        assert_eq!(zs.iter().cloned().fold(f32::NEG_INFINITY, f32::max), 8.0);
    }

    #[test]
    fn light_or_colour_mismatch_prevents_merging() {
        let mut solid = Vec::new();
        for z in 0..2 {
            for x in 0..2 {
                let light = if (x + z) % 2 == 0 { 0xF000 } else { 0xE000 };
                solid.extend_from_slice(&quad([x as f32, 8.0, z as f32], 5, 0xFF80_C040, light));
            }
        }
        let mut merged = solid.clone();
        let (before, after) = merge_solid(&mut merged);
        assert_eq!((before, after), (4, 4));
        // Attributes per quad survive untouched when nothing merges.
        assert_eq!(merged.len(), solid.len());
        let mut old_lights: Vec<u16> = solid.chunks_exact(4).map(|q| q[0].light).collect();
        let mut new_lights: Vec<u16> = merged.chunks_exact(4).map(|q| q[0].light).collect();
        old_lights.sort_unstable();
        new_lights.sort_unstable();
        assert_eq!(old_lights, new_lights);
        for q in merged.chunks_exact(4) {
            assert!(q.iter().all(|v| v.color == q[0].color && v.light == q[0].light));
        }
    }

    #[test]
    fn non_tiling_uv_is_skipped() {
        let mut solid = Vec::new();
        for x in 0..2 {
            // Half-width sprite (u spans 0..0.5): must not merge.
            let mut q = quad([x as f32, 8.0, 0.0], 5, 0xFF80_C040, 0xF000);
            for v in &mut q {
                v.uv[0] /= 2;
            }
            solid.extend_from_slice(&q);
        }
        let mut merged = solid.clone();
        let (before, after) = merge_solid(&mut merged);
        assert_eq!((before, after), (2, 2));
    }

    #[test]
    fn translucent_is_not_in_solid_input() {
        // merge_solid only ever receives SectionMesh::solid, so translucent
        // quads are never passed here. This checks the function leaves an
        // empty input unchanged and does not panic.
        let mut empty = Vec::new();
        assert_eq!(merge_solid(&mut empty), (0, 0));
    }

    #[test]
    fn mixed_ao_non_full_duplicate_and_mergeable_quads_all_survive() {
        let mut solid = Vec::new();
        // 2x2 mergeable flat faces (4 quads -> 1 merged quad).
        for z in 0..2 {
            for x in 0..2 {
                solid.extend_from_slice(&quad([x as f32, 4.0, z as f32], 5, 0xFFAA_BBCC, 0xF000));
            }
        }
        // Duplicate face occupying the same cell as (0, 4, 0) must not be dropped.
        let dup = quad([0.0, 4.0, 0.0], 5, 0xFFAA_BBCC, 0xF000);
        solid.extend_from_slice(&dup);
        // Smooth-lit / AO-shaded face (non-uniform vertex colors).
        let mut ao_quad = quad([3.0, 4.0, 0.0], 7, 0xFFFF_FFFF, 0xE000);
        ao_quad[0].color = 0xFF80_8080;
        ao_quad[2].light = 0xD000;
        solid.extend_from_slice(&ao_quad);
        // Non-full-cube slab / half-height face.
        let slab = [
            TerrainVertex::new([5.0, 4.5, 0.0], [0.0, 0.0], 9, 0xFF11_2233, 0xC000),
            TerrainVertex::new([6.0, 4.5, 0.0], [1.0, 0.0], 9, 0xFF11_2233, 0xC000),
            TerrainVertex::new([6.0, 4.5, 1.0], [1.0, 1.0], 9, 0xFF11_2233, 0xC000),
            TerrainVertex::new([5.0, 4.5, 1.0], [0.0, 1.0], 9, 0xFF11_2233, 0xC000),
        ];
        solid.extend_from_slice(&slab);
        // Sub-sprite / flower / plant face.
        let mut plant = quad([7.0, 4.0, 0.0], 11, 0xFF44_5566, 0xF000);
        plant[1].uv[0] /= 2;
        plant[2].uv[0] /= 2;
        solid.extend_from_slice(&plant);

        let (before, after) = merge_solid(&mut solid);
        let quad_eq = |a: &[TerrainVertex], b: &[TerrainVertex; 4]| {
            a.len() == 4
                && a.iter()
                    .zip(b.iter())
                    .all(|(x, y)| bytemuck::bytes_of(x) == bytemuck::bytes_of(y))
        };
        assert_eq!(before, 8);
        // 4 mergeable -> 1, plus 4 passthrough quads (dup + ao + slab + plant) = 5.
        assert_eq!(after, 5);
        assert_eq!(solid.len(), 5 * 4);
        assert!(solid.chunks_exact(4).any(|q| quad_eq(q, &dup)));
        assert!(solid.chunks_exact(4).any(|q| quad_eq(q, &ao_quad)));
        assert!(solid.chunks_exact(4).any(|q| quad_eq(q, &slab)));
        assert!(solid.chunks_exact(4).any(|q| quad_eq(q, &plant)));
    }

    /// A full-sprite face on the +X plane: U runs along Z and V along Y.
    fn x_face(
        origin: [f32; 3],
        layer: u16,
        color: u32,
        light: u16,
    ) -> [TerrainVertex; 4] {
        let [x, y, z] = origin;
        let pos = [
            [x, y, z],
            [x, y, z + 1.0],
            [x, y + 1.0, z + 1.0],
            [x, y + 1.0, z],
        ];
        let uv = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        std::array::from_fn(|i| TerrainVertex::new(pos[i], uv[i], layer, color, light))
    }

    #[test]
    fn x_faces_merge_with_u_along_z_and_v_along_y() {
        // Two touching East faces (face nibble 5) on the same plane.
        let color = 0x5F80_C040;
        let mut solid = Vec::new();
        for z in 0..2 {
            solid.extend_from_slice(&x_face([4.0, 0.0, z as f32], 7, color, 0xF000));
        }
        let (before, after) = merge_solid(&mut solid);
        assert_eq!((before, after), (2, 1));
        assert_eq!(solid.len(), 4);
        // U spans the two blocks (2 * 32 tiled steps), V spans one block.
        let us: Vec<u16> = solid.iter().map(|v| v.uv[0]).collect();
        let vs: Vec<u16> = solid.iter().map(|v| v.uv[1]).collect();
        assert_eq!(us.iter().copied().min(), Some(0));
        assert_eq!(us.iter().copied().max(), Some(64));
        assert_eq!(vs.iter().copied().min(), Some(0));
        assert_eq!(vs.iter().copied().max(), Some(32));
        // U follows Z, V follows Y; the normal axis stays at the plane.
        for v in &solid {
            assert_eq!(v.pos[0], 4.0);
            assert_eq!(v.uv[0], (v.pos[2] * 32.0) as u16);
            assert_eq!(v.uv[1], (v.pos[1] * 32.0) as u16);
        }
        let zs: Vec<f32> = solid.iter().map(|v| v.pos[2]).collect();
        let ys: Vec<f32> = solid.iter().map(|v| v.pos[1]).collect();
        assert_eq!(zs.iter().cloned().fold(f32::INFINITY, f32::min), 0.0);
        assert_eq!(zs.iter().cloned().fold(f32::NEG_INFINITY, f32::max), 2.0);
        assert_eq!(ys.iter().cloned().fold(f32::INFINITY, f32::min), 0.0);
        assert_eq!(ys.iter().cloned().fold(f32::NEG_INFINITY, f32::max), 1.0);
    }

    #[test]
    fn fluid_face_bits_survive_untouched() {
        // Water quads carry the fluid marker (high nibble 8..=13).
        let fluid = (0x8u32 | 5) << 28 | 0x0F80_C040;
        let mut solid = Vec::new();
        for z in 0..2 {
            solid.extend_from_slice(&x_face([4.0, 0.0, z as f32], 7, fluid, 0xF000));
        }
        let expected = solid.clone();
        let (before, after) = merge_solid(&mut solid);
        assert_eq!((before, after), (2, 2));
        for (a, b) in solid.iter().zip(expected.iter()) {
            assert_eq!(a.color, b.color, "fluid face bits must not be overwritten");
            assert_eq!(a.color >> 28, 0xD);
        }
    }

    #[test]
    fn single_cube_with_ao_and_plant_preserves_all_quads() {
        let quad_eq = |a: &[TerrainVertex], b: &[TerrainVertex; 4]| {
            a.len() == 4
                && a.iter()
                    .zip(b.iter())
                    .all(|(x, y)| bytemuck::bytes_of(x) == bytemuck::bytes_of(y))
        };
        let cube = quad([0.0, 0.0, 0.0], 1, 0xFFFF_FFFF, 0xF000);
        let mut ao = quad([1.0, 0.0, 0.0], 2, 0xFFFF_FFFF, 0xF000);
        ao[1].color = 0xFF99_9999;
        let mut plant = quad([2.0, 0.0, 0.0], 3, 0xFF22_AA22, 0xF000);
        for v in &mut plant {
            v.uv[1] /= 2;
        }
        let mut solid = Vec::new();
        solid.extend_from_slice(&cube);
        solid.extend_from_slice(&ao);
        solid.extend_from_slice(&plant);
        let (before, after) = merge_solid(&mut solid);
        assert_eq!((before, after), (3, 3));
        assert_eq!(solid.len(), 12);
        assert!(solid.chunks_exact(4).any(|q| quad_eq(q, &cube)));
        assert!(solid.chunks_exact(4).any(|q| quad_eq(q, &ao)));
        assert!(solid.chunks_exact(4).any(|q| quad_eq(q, &plant)));
    }
}
