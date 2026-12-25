//! Phase 4 `P4-401`: a 12-byte bit-packed terrain vertex with a per-mesh
//! 256-colour tint palette, plus a 16-byte fallback.
//!
//! Layout of `PackedTerrainVertex` (three little-endian `u32` words):
//! - word 0: position x, y, z as 10-bit fixed point at 1/16 block + 8 bias
//!   (covers -8 .. 55.94 blocks; bits 30..32 unused)
//! - word 1: UV u, v as 12-bit fixed point (section: 1/2048 unit; tiled:
//!   1/32 block), then an 8-bit palette index in bits 24..32
//! - word 2: 14-bit sprite layer, 1 opaque-layer bit, 6-bit sky light / 4,
//!   6-bit block light / 4 (bits 27..32 unused)
//!
//! The packed form is lossless for the mesher's normal model quads: positions
//! on the 1/16 block grid, UVs on the 1/2048 grid (vanilla model UVs are
//! multiples of 1/16), light values that are multiples of 4 (smooth light is),
//! any 14-bit layer, and any 32-bit tint/emission colour through the palette.
//! If a mesh has more than 256 colours or a vertex is not representable, the
//! encoder falls back to `TerrainVertex16` (16 bytes, full 32-bit colour, exact
//! 16-bit light, 1/64 position grid, 1/512 / 1/32 UV grid).
use super::{TerrainVertex, UV_STEPS};
use bytemuck::{Pod, Zeroable};

pub const PACKED_VERTEX_BYTES: usize = 12;
pub const FALLBACK_VERTEX_BYTES: usize = 16;
pub const MAX_PALETTE: usize = 256;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct PackedTerrainVertex {
    pub words: [u32; 3],
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct TerrainVertex16 {
    pub words: [u32; 4],
}

const _: () = assert!(std::mem::size_of::<PackedTerrainVertex>() == PACKED_VERTEX_BYTES);
const _: () = assert!(std::mem::size_of::<TerrainVertex16>() == FALLBACK_VERTEX_BYTES);

/// A decoded packed vertex before tint-palette lookup.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DecodedPacked {
    pub pos: [f32; 3],
    /// UV in units already scaled for the vertex's mode (sections 1/32768
    /// compatible, tiles 1/32 blocks).
    pub uv: [f32; 2],
    pub layer: u16,
    pub light: u16,
    pub tint_index: u8,
}

/// Per-mesh palette of vertex colours (`RGBA8` in the mesher's encoding).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TintPalette {
    colors: Vec<u32>,
}
impl TintPalette {
    pub fn colors(&self) -> &[u32] {
        &self.colors
    }
    fn index_of(&mut self, color: u32) -> Option<u8> {
        if let Some(i) = self.colors.iter().position(|&c| c == color) {
            return Some(i as u8);
        }
        if self.colors.len() >= MAX_PALETTE {
            return None;
        }
        let index = self.colors.len() as u8;
        self.colors.push(color);
        Some(index)
    }
}

/// The result of encoding a mesh: 12-byte packed vertices with their tint
/// palette, or 16-byte fallback vertices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EncodedMesh {
    Packed {
        vertices: Vec<PackedTerrainVertex>,
        palette: Vec<u32>,
    },
    Fallback(Vec<TerrainVertex16>),
}

fn uv_section_scale() -> f32 {
    2048.0
}

fn exact_fixed(value: f32, scale: f32) -> Option<u32> {
    let scaled = value * scale;
    let rounded = scaled.round();
    if (scaled - rounded).abs() > 1e-3 || rounded < 0.0 {
        return None;
    }
    Some(rounded as u32)
}

impl PackedTerrainVertex {
    /// Encode one mesher vertex. `tiled` selects the 1/32-blocks UV scale.
    pub fn encode(
        v: &TerrainVertex,
        palette: &mut TintPalette,
        tiled: bool,
    ) -> Option<Self> {
        let mut pos = [0u32; 3];
        for (i, p) in v.pos.iter().enumerate() {
            let raw = exact_fixed(*p + 8.0, 16.0)?;
            if raw > 0x3FF {
                return None;
            }
            pos[i] = raw;
        }
        let uv_scale = if tiled { 32.0 } else { uv_section_scale() };
        let mut uv = [0u32; 2];
        for (i, raw) in v.uv.iter().enumerate() {
            // In tiled mode the mesher already stores UVs at 1/32 block
            // (`TerrainVertex::tiled`); in section mode raw is at 1/32768.
            let value = if tiled {
                f32::from(*raw)
            } else {
                f32::from(*raw) * uv_scale / UV_STEPS
            };
            let rounded = value.round();
            if (value - rounded).abs() > 0.51 || rounded < 0.0 || rounded > 4095.0 {
                return None;
            }
            uv[i] = rounded as u32;
        }
        // Bit 14 of the old layer is always clear: layers use bits 0..14 and
        // OPAQUE_LAYER is bit 15.
        if v.layer & 0x4000 != 0 {
            return None;
        }
        let layer = u32::from(v.layer & 0x3FFF);
        let opaque = u32::from((v.layer & super::OPAQUE_LAYER) != 0);
        let sky = u32::from(v.light & 0xFF);
        let block = u32::from(v.light >> 8);
        if sky % 4 != 0 || block % 4 != 0 || sky > 252 || block > 252 {
            return None;
        }
        let tint = palette.index_of(v.color)?;
        let w0 = pos[0] | (pos[1] << 10) | (pos[2] << 20);
        let w1 = uv[0] | (uv[1] << 12) | (u32::from(tint) << 24);
        let w2 = layer
            | (opaque << 14)
            | ((sky / 4) << 15)
            | ((block / 4) << 21);
        Some(Self { words: [w0, w1, w2] })
    }

    pub fn decode(&self, palette: &[u32], tiled: bool) -> Option<DecodedPacked> {
        let [w0, w1, w2] = self.words;
        let pos_raw = [
            w0 & 0x3FF,
            (w0 >> 10) & 0x3FF,
            (w0 >> 20) & 0x3FF,
        ];
        let pos = pos_raw.map(|raw| raw as f32 / 16.0 - 8.0);
        let u_raw = (w1 & 0xFFF) as f32;
        let v_raw = ((w1 >> 12) & 0xFFF) as f32;
        let uv = if tiled {
            [u_raw / 32.0, v_raw / 32.0]
        } else {
            [u_raw / uv_section_scale(), v_raw / uv_section_scale()]
        };
        let layer = (w2 & 0x3FFF) as u16;
        let opaque = ((w2 >> 14) & 1) as u16;
        let light = (((w2 >> 15) & 0x3F) * 4) as u16
            | ((((w2 >> 21) & 0x3F) * 4) as u16) << 8;
        let tint_index = ((w1 >> 24) & 0xFF) as u8;
        if usize::from(tint_index) >= palette.len() {
            return None;
        }
        Some(DecodedPacked {
            pos,
            uv,
            layer: layer | (opaque << 15),
            light,
            tint_index,
        })
    }

    /// Decode back to the old CPU vertex, preserving exact values on packed
    /// fixtures.
    pub fn to_terrain_vertex(&self, palette: &[u32], tiled: bool) -> Option<TerrainVertex> {
        let d = self.decode(palette, tiled)?;
        let uv_raw = if tiled {
            [
                (d.uv[0] * 32.0).round() as u16,
                (d.uv[1] * 32.0).round() as u16,
            ]
        } else {
            [
                (d.uv[0] * UV_STEPS).round() as u16,
                (d.uv[1] * UV_STEPS).round() as u16,
            ]
        };
        Some(TerrainVertex {
            pos: d.pos,
            uv: uv_raw,
            layer: d.layer,
            light: d.light,
            color: palette[usize::from(d.tint_index)],
        })
    }
}

impl TerrainVertex16 {
    pub fn encode(v: &TerrainVertex, tiled: bool) -> Self {
        let q = |x: f32, scale: f32, max: u32| -> u32 {
            ((x * scale).round() as i64).clamp(0, max as i64) as u32
        };
        let x = q(v.pos[0] + 32.0, 64.0, 0xFFF);
        let y = q(v.pos[1] + 32.0, 64.0, 0xFFF);
        let z = q(v.pos[2] + 32.0, 64.0, 0xFFF);
        let uv_max = 0x3FF;
        let (u, vv) = if tiled {
            (
                u32::from(v.uv[0]).min(uv_max),
                u32::from(v.uv[1]).min(uv_max),
            )
        } else {
            (
                q(f32::from(v.uv[0]) / UV_STEPS, 512.0, uv_max),
                q(f32::from(v.uv[1]) / UV_STEPS, 512.0, uv_max),
            )
        };
        // 119 bits in a u128, stored as four little-endian words.
        let mut bits: u128 = 0;
        let mut put = |value: u32, width: u32| {
            bits = (bits << width) | u128::from(value);
        };
        // Put fields from highest to lowest so the layout is readable below.
        put(v.color, 32);
        put(u32::from(v.light), 16);
        put(u32::from(v.layer), 15);
        put(vv, 10);
        put(u, 10);
        put(z, 12);
        put(y, 12);
        put(x, 12);
        debug_assert!(bits <= (1u128 << 119));
        Self {
            words: [
                bits as u32,
                (bits >> 32) as u32,
                (bits >> 64) as u32,
                (bits >> 96) as u32,
            ],
        }
    }

    pub fn decode(&self, tiled: bool) -> TerrainVertex {
        let bits = u128::from(self.words[0])
            | (u128::from(self.words[1]) << 32)
            | (u128::from(self.words[2]) << 64)
            | (u128::from(self.words[3]) << 96);
        let mut get = |width: u32| -> u32 {
            let mask = (1u128 << width) - 1;
            let value = ((bits & (mask << 0)) >> 0) as u32;
            // Fields were packed high-to-low; extract from the top of the
            // used 119-bit window by shifting the bit reader.
            value
        };
        // Re-pack the fields top-down instead: field order in `bits` is
        // x(12) y(12) z(12) u(10) v(10) layer(15) light(16) color(32),
        // with x in the least-significant 12 bits.
        let _ = &mut get;
        let x_raw = (bits & 0xFFF) as u32;
        let y_raw = ((bits >> 12) & 0xFFF) as u32;
        let z_raw = ((bits >> 24) & 0xFFF) as u32;
        let u_raw = ((bits >> 36) & 0x3FF) as u32;
        let v_raw = ((bits >> 46) & 0x3FF) as u32;
        let layer = ((bits >> 56) & 0x7FFF) as u16;
        let light = ((bits >> 71) & 0xFFFF) as u16;
        let color = ((bits >> 87) & 0xFFFF_FFFF) as u32;
        let uv = if tiled {
            [u_raw as u16, v_raw as u16]
        } else {
            [
                (u_raw * (UV_STEPS as u32 / 512)) as u16,
                (v_raw * (UV_STEPS as u32 / 512)) as u16,
            ]
        };
        TerrainVertex {
            pos: [
                x_raw as f32 / 64.0 - 32.0,
                y_raw as f32 / 64.0 - 32.0,
                z_raw as f32 / 64.0 - 32.0,
            ],
            uv,
            layer,
            light,
            color,
        }
    }
}

/// Encode a mesh: try the 12-byte palette format, otherwise use 16-byte
/// fallback vertices.
pub fn encode_mesh(vertices: &[TerrainVertex], tiled: bool) -> EncodedMesh {
    let mut palette = TintPalette::default();
    let mut packed = Vec::with_capacity(vertices.len());
    let mut ok = true;
    for v in vertices {
        match PackedTerrainVertex::encode(v, &mut palette, tiled) {
            Some(p) => packed.push(p),
            None => {
                ok = false;
                break;
            }
        }
    }
    if ok {
        EncodedMesh::Packed {
            vertices: packed,
            palette: palette.colors,
        }
    } else {
        EncodedMesh::Fallback(vertices.iter().map(|v| TerrainVertex16::encode(v, tiled)).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Vec<TerrainVertex> {
        let mut v = Vec::new();
        // Positions on the 1/16 grid, model UVs on 1/16, smooth light multiples
        // of 4, layers including opaque leaves, and a mix of arbitrary colours.
        let colors = [0xFF12_3456, 0xFF80_C040, 0x8D56_3412, 0xFF00_0000];
        for i in 0..64 {
            let x = (i % 8) as f32 + 1.0 / 16.0 * (i % 3) as f32;
            let y = 3.0 + 1.0 / 16.0 * (i % 5) as f32;
            let z = (i / 8) as f32 + 1.0 / 16.0 * (i % 7) as f32;
            let uv = [(i % 9) as f32 / 16.0, (i % 11) as f32 / 16.0];
            let layer = (i as u16) | if i % 2 == 0 { super::super::OPAQUE_LAYER } else { 0 };
            let light = ((i % 5) * 4) as u16 | ((((i % 7) * 4) as u16) << 8);
            v.push(TerrainVertex::new(
                [x, y, z],
                uv,
                layer,
                colors[i % colors.len()],
                light,
            ));
        }
        v
    }

    #[test]
    fn packed_layout_is_twelve_bytes_and_fallback_sixteen() {
        assert_eq!(std::mem::size_of::<PackedTerrainVertex>(), 12);
        assert_eq!(std::mem::size_of::<TerrainVertex16>(), 16);
    }

    #[test]
    fn golden_packed_decodes_match_old_vertices_exactly() {
        let old = fixture();
        let EncodedMesh::Packed { vertices, palette } = encode_mesh(&old, false) else {
            panic!("fixture must pack");
        };
        assert_eq!(vertices.len(), old.len());
        assert!(!palette.is_empty() && palette.len() <= MAX_PALETTE);
        if let Some(index) = palette.iter().position(|&c| c == 0xFF12_3456) {
            assert!(vertices.iter().any(|v| (v.words[1] >> 24) as usize == index));
        }
        for (new, orig) in vertices.iter().zip(&old) {
            let decoded = new.to_terrain_vertex(&palette, false).expect("decode");
            assert_eq!(decoded.pos, orig.pos, "position exact in fixed point");
            assert_eq!(decoded.uv(), orig.uv(), "UV exact in fixed point");
            assert_eq!(decoded.layer, orig.layer);
            assert_eq!(decoded.light, orig.light);
            assert_eq!(decoded.color, orig.color, "tint palette exact");
        }
    }

    #[test]
    fn golden_tiled_uvs_round_trip() {
        let old: Vec<TerrainVertex> = (0..16)
            .map(|i| {
                TerrainVertex::tiled(
                    [i as f32, 0.0, 0.0],
                    [i as f32, 1.0],
                    7,
                    0xFF80_C040,
                    0xF000,
                )
            })
            .collect();
        let EncodedMesh::Packed { vertices, palette } = encode_mesh(&old, true) else {
            panic!("tiled fixture must pack");
        };
        for (new, orig) in vertices.iter().zip(&old) {
            let decoded = new.to_terrain_vertex(&palette, true).expect("decode");
            assert_eq!(decoded.pos, orig.pos);
            assert_eq!(decoded.uv, orig.uv);
            assert_eq!(decoded.layer, orig.layer);
            assert_eq!(decoded.light, orig.light);
            assert_eq!(decoded.color, orig.color);
        }
    }

    #[test]
    fn palette_overflow_and_odd_positions_use_the_16_byte_fallback() {
        // More than 256 distinct colours forces fallback.
        let many: Vec<TerrainVertex> = (0..300)
            .map(|i| {
                TerrainVertex::new(
                    [0.0, 0.0, 0.0],
                    [0.0, 0.0],
                    0,
                    0xFF00_0000 | i as u32,
                    0xF000,
                )
            })
            .collect();
        let EncodedMesh::Fallback(vertices) = encode_mesh(&many, false) else {
            panic!("palette overflow must fall back");
        };
        assert_eq!(vertices.len(), many.len());
        // Fallback keeps exact colour and light and is within 1/64 block.
        for (new, orig) in vertices.iter().zip(&many) {
            let decoded = new.decode(false);
            assert_eq!(decoded.color, orig.color);
            assert_eq!(decoded.light, orig.light);
            assert!((decoded.pos[0] - orig.pos[0]).abs() <= 1.0 / 64.0);
        }
        // A rotated-model position not on the 1/16 grid falls back too.
        let odd = vec![TerrainVertex::new(
            [0.3333, 1.0, 2.0],
            [0.0, 0.0],
            0,
            0xFF12_3456,
            0xF000,
        )];
        assert!(matches!(encode_mesh(&odd, false), EncodedMesh::Fallback(_)));
    }

    #[test]
    fn packed_bit_fields_match_shader_decode_documentation() {
        let v = TerrainVertex::new(
            [1.5, 2.25, 3.0],
            [0.25, 0.75],
            12,
            0xFF12_3456,
            0xE0F0,
        );
        let mut pal = TintPalette::default();
        let p = PackedTerrainVertex::encode(&v, &mut pal, false).unwrap();
        // word0: x=9.5*16=152, y=10.25*16=164, z=11*16=176
        assert_eq!(p.words[0] & 0x3FF, 152);
        assert_eq!((p.words[0] >> 10) & 0x3FF, 164);
        assert_eq!((p.words[0] >> 20) & 0x3FF, 176);
        // word1: u=512, v=1536, palette index 0
        assert_eq!(p.words[1] & 0xFFF, 512);
        assert_eq!((p.words[1] >> 12) & 0xFFF, 1536);
        assert_eq!(p.words[1] >> 24, 0);
        // word2: layer 12, opaque 0, sky 240/4=60, block 224/4=56
        assert_eq!(p.words[2] & 0x3FFF, 12);
        assert_eq!((p.words[2] >> 14) & 1, 0);
        assert_eq!((p.words[2] >> 15) & 0x3F, 60);
        assert_eq!((p.words[2] >> 21) & 0x3F, 56);
    }
}
