//! Dedicated wgpu skinned-mesh pipeline for Auto-LOD 3D `.glb` avatars.
//! Uses `array<mat4x4<f32>, 64>` per-avatar joint uniforms (WGSL source validated
//! against SPIR-V, HLSL DX12 and GLSL ES 300 by the unit test below) and samples
//! Minecraft block/sky light + fog so avatars blend into the world.

use std::collections::HashMap;

use glam::{Mat4, Vec3};

use super::anim::{
    AnimInput, Gesture, SecondaryFlowState, sample_joint_matrices, sample_joint_matrices_with_flow,
    static_model_motion, step_secondary_flow,
};
use super::mesh::GltfModel;
use super::{MAX_JOINTS, global};

pub const MAX_SLOTS: usize = 16;

/// One avatar submitted by the game runtime for this frame.
#[derive(Clone, Debug)]
pub struct AvatarDraw {
    pub entity_key: u32,
    pub model_id: String,
    pub position: [f32; 3],
    /// Body yaw in degrees (Minecraft yaw).
    pub yaw: f32,
    /// Head yaw relative to body, degrees.
    pub head_yaw: f32,
    /// Head pitch in degrees.
    pub head_pitch: f32,
    pub scale: f32,
    pub y_offset: f32,
    pub yaw_offset_deg: f32,
    /// Combined block + sky light, 0..1.
    pub light: f32,
    /// Horizontal speed in blocks per second.
    pub speed: f32,
    pub airborne: bool,
    pub sneaking: bool,
    /// Right-hand (mainhand) attack swing progress 1.0 -> 0.0.
    pub swing: f32,
    /// Left-hand (offhand) attack swing progress 1.0 -> 0.0.
    pub swing_left: f32,
    /// Body turn rate in degrees per second (for subtle turn-lean on static meshes).
    pub turn_rate: f32,
    /// Hurt / recoil intensity 0.0 -> 1.0.
    pub hurt: f32,
    /// Active expressive gesture overlay.
    pub gesture: Gesture,
    /// Elapsed seconds inside the active gesture.
    pub gesture_time: f32,
    /// Animation clock in seconds.
    pub time: f32,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GlbGlobals {
    view_proj: [[f32; 4]; 4],
    view: [[f32; 4]; 4],
    fog_color: [f32; 4],
    fog: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct AvatarUniform {
    joints: [[[f32; 4]; 4]; MAX_JOINTS],
    model: [[f32; 4]; 4],
    params: [f32; 4],
}

struct Slot {
    buffer: wgpu::Buffer,
    bind: wgpu::BindGroup,
}

struct GpuModel {
    vertex: wgpu::Buffer,
    index: wgpu::Buffer,
    index_count: u32,
    texture: wgpu::BindGroup,
    joint_count: u32,
    last_frame: u64,
}

/// Objective 4: world-axis offset of a hand bone from the entity origin.
/// Skin matrices are `global_pose * inverse_bind`, so recovering the bone's
/// model-space global pose is `joint * inverse_bind.inverse()`, then applying
/// the avatar world matrix. Returns `None` for unrigged models / missing bones
/// (callers keep the vanilla side-anchor item transform as the fallback).
fn hand_offset(
    joints: &[Mat4],
    inverse_bind: &[Mat4],
    bone: Option<usize>,
    world: Mat4,
) -> Option<[f32; 3]> {
    let idx = bone?;
    let joint = joints.get(idx).copied()?;
    let bind = inverse_bind.get(idx).copied().unwrap_or(Mat4::IDENTITY);
    let global_pose = joint * bind.inverse();
    let hand_world = world.transform_point3(global_pose.transform_point3(Vec3::ZERO));
    let origin = world.transform_point3(Vec3::ZERO);
    Some((hand_world - origin).to_array())
}

fn make_buffer(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    data: &[u8],
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    let size = (data.len().max(4)) as u64;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    if !data.is_empty() {
        queue.write_buffer(&buffer, 0, data);
    }
    buffer
}

fn upload_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> wgpu::Texture {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("glb base color"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    // wgpu requires each row of `write_texture` data to be aligned to 256 bytes.
    let row_bytes = (width as usize) * 4;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize;
    let padded_row = row_bytes.div_ceil(align) * align;
    let data: Vec<u8> = if padded_row == row_bytes {
        rgba.to_vec()
    } else {
        let mut padded = vec![0u8; padded_row * height as usize];
        for y in 0..height as usize {
            let src = y * row_bytes;
            let dst = y * padded_row;
            if src + row_bytes <= rgba.len() {
                padded[dst..dst + row_bytes].copy_from_slice(&rgba[src..src + row_bytes]);
            }
        }
        padded
    };
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(padded_row as u32),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    texture
}

impl GpuModel {
    fn upload(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture_layout: &wgpu::BindGroupLayout,
        model: &GltfModel,
    ) -> Self {
        let vertex = make_buffer(
            device,
            queue,
            "glb vertices",
            bytemuck::cast_slice(&model.vertices),
            wgpu::BufferUsages::VERTEX,
        );
        let index = make_buffer(
            device,
            queue,
            "glb indices",
            bytemuck::cast_slice(&model.indices),
            wgpu::BufferUsages::INDEX,
        );
        let texture = upload_texture(
            device,
            queue,
            model.texture.width,
            model.texture.height,
            &model.texture.rgba,
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("glb sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("glb texture group"),
            layout: texture_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });
        Self {
            vertex,
            index,
            index_count: model.indices.len() as u32,
            texture: bind,
            joint_count: model.joint_count() as u32,
            last_frame: 0,
        }
    }
}

pub struct GlbRenderer {
    pipeline: wgpu::RenderPipeline,
    globals_buffer: wgpu::Buffer,
    globals_bind: wgpu::BindGroup,
    texture_layout: wgpu::BindGroupLayout,
    slots: Vec<Slot>,
    models: HashMap<String, GpuModel>,
    flow_states: HashMap<u32, (SecondaryFlowState, u64)>,
    /// Cached joint matrices for distant avatars (>24 blocks), refreshed every 2nd frame.
    joint_cache: HashMap<u32, (Vec<Mat4>, u64)>,
    draws: Vec<(usize, String)>,
    key_buf: String,
    frame: u64,
}

impl GlbRenderer {
    #[must_use]
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("glb_skin.wgsl"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(include_str!(
                "glb_skin.wgsl"
            ))),
        });
        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("glb globals layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let avatar_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("glb avatar layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("glb texture layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("glb pipeline layout"),
            bind_group_layouts: &[Some(&globals_layout), Some(&avatar_layout), Some(&texture_layout)],
            ..Default::default()
        });
        const ATTRS: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
            0 => Float32x3,
            1 => Float32x3,
            2 => Float32x2,
            3 => Uint32x4,
            4 => Float32x4
        ];
        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<super::mesh::Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &ATTRS,
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("glb skin pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(vertex_layout)],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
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
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let globals_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("glb globals"),
            size: std::mem::size_of::<GlbGlobals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("glb globals group"),
            layout: &globals_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals_buffer.as_entire_binding(),
            }],
        });
        let mut slots = Vec::with_capacity(MAX_SLOTS);
        for i in 0..MAX_SLOTS {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("glb avatar uniform"),
                size: std::mem::size_of::<AvatarUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("glb avatar group"),
                layout: &avatar_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                }],
            });
            slots.push(Slot { buffer, bind });
            let _ = i;
        }
        Self {
            pipeline,
            globals_buffer,
            globals_bind,
            texture_layout,
            slots,
            models: HashMap::new(),
            flow_states: HashMap::new(),
            joint_cache: HashMap::new(),
            draws: Vec::new(),
            key_buf: String::with_capacity(64),
            frame: 0,
        }
    }

    /// Uploads/updates per-avatar uniforms for this frame (before the render pass).
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        view_proj: Mat4,
        view: Mat4,
        fog_color: [f32; 4],
        fog: [f32; 4],
    ) {
        self.frame = self.frame.wrapping_add(1);
        self.draws.clear();

        let store = global();
        if store.take_gpu_trim() {
            self.trim(true);
        }
        // Zero-avatar fast path: skip uniform upload + mutex/vec clone when no GLB is queued.
        if store.avatar_count() == 0 {
            store.store_hand_offsets(HashMap::new());
            if !self.models.is_empty() && self.frame % 60 == 0 {
                self.evict_stale();
            }
            return;
        }
        let Some(tier) = store.effective_tier() else {
            store.store_hand_offsets(HashMap::new());
            if !self.models.is_empty() && self.frame % 60 == 0 {
                self.evict_stale();
            }
            return;
        };
        let globals = GlbGlobals {
            view_proj: view_proj.to_cols_array_2d(),
            view: view.to_cols_array_2d(),
            fog_color,
            fog,
        };
        queue.write_buffer(&self.globals_buffer, 0, bytemuck::bytes_of(&globals));
        let draws = store.current_avatars();
        let cam = view.inverse().w_axis.truncate();
        let mut frame_hand_offsets: HashMap<u32, (Option<[f32; 3]>, Option<[f32; 3]>)> =
            HashMap::new();
        for (i, draw) in draws.iter().enumerate() {
            if i >= MAX_SLOTS {
                break;
            }
            let Some(model) = store.ready_model(&draw.model_id) else {
                continue;
            };
            // Reuse scratch key buffer to avoid per-frame format!() heap allocations.
            self.key_buf.clear();
            for b in draw.model_id.bytes() {
                self.key_buf.push((b.to_ascii_lowercase()) as char);
            }
            self.key_buf.push('|');
            self.key_buf.push((b'0' + tier.min(9)) as char);
            let key = if let Some(gpu) = self.models.get_mut(self.key_buf.as_str()) {
                gpu.last_frame = self.frame;
                self.key_buf.clone()
            } else {
                let key = self.key_buf.clone();
                let mut gpu = GpuModel::upload(device, queue, &self.texture_layout, &model);
                gpu.last_frame = self.frame;
                self.models.insert(key.clone(), gpu);
                key
            };
            let anim_input = AnimInput {
                speed: draw.speed,
                airborne: draw.airborne,
                sneaking: draw.sneaking,
                swing: draw.swing,
                swing_left: draw.swing_left,
                head_yaw: draw.head_yaw,
                head_pitch: draw.head_pitch,
                turn_rate: draw.turn_rate,
                hurt: draw.hurt,
                gesture: draw.gesture,
                gesture_time: draw.gesture_time,
                time: draw.time,
            };
            let far = (Vec3::new(draw.position[0], draw.position[1], draw.position[2]) - cam)
                .length_squared()
                > 24.0 * 24.0;
            let joints = if model.has_skin {
                let reuse = far
                    && ((self.frame.wrapping_add(u64::from(draw.entity_key))) & 1) == 1;
                let cached = if reuse {
                    self.joint_cache.get(&draw.entity_key).map(|c| c.0.clone())
                } else {
                    None
                };
                if let Some(cached) = cached {
                    cached
                } else {
                    let sampled = if model.bone_map.has_secondary_flow() {
                        let entry = self
                            .flow_states
                            .entry(draw.entity_key)
                            .or_insert_with(|| (SecondaryFlowState::default(), self.frame));
                        step_secondary_flow(&mut entry.0, &anim_input);
                        entry.1 = self.frame;
                        sample_joint_matrices_with_flow(&model, &anim_input, Some(&entry.0))
                    } else {
                        sample_joint_matrices(&model, &anim_input)
                    };
                    if far {
                        self.joint_cache
                            .insert(draw.entity_key, (sampled.clone(), self.frame));
                    }
                    sampled
                }
            } else {
                Vec::new()
            };
            let mut uniform = AvatarUniform {
                joints: [[[0.0; 4]; 4]; MAX_JOINTS],
                model: Mat4::IDENTITY.to_cols_array_2d(),
                params: [draw.light.clamp(0.05, 1.0), if model.has_skin { 1.0 } else { 0.0 }, 0.0, 0.0],
            };
            if model.has_skin {
                for j in 0..MAX_JOINTS {
                    uniform.joints[j] = Mat4::IDENTITY.to_cols_array_2d();
                }
                for (j, m) in joints.iter().take(MAX_JOINTS).enumerate() {
                    uniform.joints[j] = m.to_cols_array_2d();
                }
            }
            // Static / unrigged meshes (0 joints) get subtle, strictly clamped
            // upright breathing, walk-bob, turn-lean, and gesture feedback.
            let static_m = if model.has_skin {
                None
            } else {
                Some(static_model_motion(&anim_input))
            };
            let bob = static_m.map_or(0.0, |m| m.bob_y);
            let pitch = static_m.map_or(0.0, |m| m.pitch_x);
            let roll = static_m.map_or(0.0, |m| m.roll_z);
            let extra_yaw = static_m.map_or(0.0, |m| m.yaw_y);
            let scale = draw.scale.max(0.05) * static_m.map_or(1.0, |m| m.breathe_scale);
            let world = Mat4::from_translation(Vec3::new(
                draw.position[0],
                draw.position[1] + draw.y_offset + bob,
                draw.position[2],
            )) * Mat4::from_rotation_y(
                (draw.yaw + draw.yaw_offset_deg).to_radians() + extra_yaw,
            ) * Mat4::from_rotation_x(pitch)
                * Mat4::from_rotation_z(roll)
                * Mat4::from_scale(Vec3::splat(scale));
            uniform.model = world.to_cols_array_2d();
            queue.write_buffer(&self.slots[i].buffer, 0, bytemuck::bytes_of(&uniform));
            if model.has_skin && !joints.is_empty() {
                let right = hand_offset(
                    &joints,
                    &model.inverse_bind,
                    model.bone_map.hand_r,
                    world,
                );
                let left = hand_offset(
                    &joints,
                    &model.inverse_bind,
                    model.bone_map.hand_l,
                    world,
                );
                if right.is_some() || left.is_some() {
                    frame_hand_offsets.insert(draw.entity_key, (right, left));
                }
            }
            if let Some(gpu) = self.models.get_mut(&key) {
                gpu.last_frame = self.frame;
            }
            self.draws.push((i, key));
        }
        store.store_hand_offsets(frame_hand_offsets);
        if !self.models.is_empty() && self.frame % 60 == 0 {
            self.evict_stale();
        }
    }

    fn evict_stale(&mut self) {
        let frame = self.frame;
        // Evict ALL unused GPU models (rigged and unrigged) to prevent permanent VRAM leaks.
        self.models
            .retain(|_, gpu| frame.saturating_sub(gpu.last_frame) < 300);
        self.flow_states
            .retain(|_, (_, last)| frame.saturating_sub(*last) < 300);
        self.joint_cache
            .retain(|_, (_, last)| frame.saturating_sub(*last) < 300);
    }

    /// Drops cached GPU buffers/textures (called from `trim_gpu_memory()` and
    /// Android `onTrimMemory` under memory pressure).
    pub fn trim(&mut self, aggressive: bool) {
        if aggressive {
            let current = self.frame;
            self.models.retain(|_, gpu| gpu.last_frame == current);
            self.flow_states.retain(|_, (_, last)| *last == current);
            self.draws.clear();
            self.draws.shrink_to_fit();
        } else {
            let frame = self.frame;
            self.models
                .retain(|_, gpu| frame.saturating_sub(gpu.last_frame) < 60);
            self.flow_states
                .retain(|_, (_, last)| frame.saturating_sub(*last) < 60);
        }
    }

    /// Draws all prepared avatars. Call inside the world pass after the entity draw.
    /// Returns `true` when at least one avatar was drawn (so the caller restores bind group 0).
    pub fn draw<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) -> bool {
        if self.draws.is_empty() {
            return false;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.globals_bind, &[]);
        let mut drew = false;
        for (slot_index, key) in &self.draws {
            let Some(gpu) = self.models.get(key) else {
                continue;
            };
            let Some(slot) = self.slots.get(*slot_index) else {
                continue;
            };
            pass.set_bind_group(1, &slot.bind, &[]);
            pass.set_bind_group(2, &gpu.texture, &[]);
            pass.set_vertex_buffer(0, gpu.vertex.slice(..));
            pass.set_index_buffer(gpu.index.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..gpu.index_count, 0, 0..1);
            drew = true;
        }
        drew
    }
}

#[cfg(test)]
mod tests {
    use glam::{Mat4, Vec3};
    use naga::valid::{Capabilities, ValidationFlags, Validator};

    use super::hand_offset;

    #[test]
    fn hand_offset_from_joint_and_inverse_bind() {
        // Skin matrix = global_pose * inverse_bind.
        // With identity bind and global_pose at (1,2,3), offset stays (1,2,3).
        let joints = [Mat4::from_translation(Vec3::new(1.0, 2.0, 3.0))];
        let binds = [Mat4::IDENTITY];
        let world = Mat4::from_translation(Vec3::new(10.0, 0.0, 0.0));
        assert_eq!(
            hand_offset(&joints, &binds, Some(0), world),
            Some([1.0, 2.0, 3.0])
        );
        // Missing bone / unrigged model -> vanilla fallback upstream.
        assert_eq!(hand_offset(&joints, &binds, None, world), None);
        assert_eq!(hand_offset(&joints, &binds, Some(7), world), None);
        // Non-identity inverse bind (e.g. 0.01 cm->m scaled FBX rig):
        // global_pose at (0.35, 0.90, 0.10), bind_pose at (0.35, 0.90, 0.10) * scale(0.01)
        let global_pose = Mat4::from_translation(Vec3::new(0.35, 0.90, 0.10))
            * Mat4::from_scale(Vec3::splat(0.01));
        let inv_bind = global_pose.inverse();
        let skin = [global_pose * inv_bind]; // Identity at rest
        let off = hand_offset(&skin, &[inv_bind], Some(0), world).unwrap();
        assert!((off[0] - 0.35).abs() < 1e-4, "x={}", off[0]);
        assert!((off[1] - 0.90).abs() < 1e-4, "y={}", off[1]);
        assert!((off[2] - 0.10).abs() < 1e-4, "z={}", off[2]);
    }

    /// Guarantees the GLB skin shader compiles to all launch backends:
    /// SPIR-V (Vulkan), HLSL (DX12), GLSL ES 300 (Android GLES3 / PowerVR / Mali).
    #[test]
    fn glb_skin_shader_validates_for_all_backends() {
        let source = include_str!("glb_skin.wgsl");
        let module = naga::front::wgsl::parse_str(source).expect("glb_skin.wgsl parse");
        let info = Validator::new(ValidationFlags::all(), Capabilities::all())
            .validate(&module)
            .expect("glb_skin.wgsl validate");
        for ep in &module.entry_points {
            let spv_opts = naga::back::spv::Options::default();
            let spv_pipe = naga::back::spv::PipelineOptions {
                shader_stage: ep.stage,
                entry_point: ep.name.clone(),
            };
            let spv = naga::back::spv::write_vec(&module, &info, &spv_opts, Some(&spv_pipe))
                .expect("SPIR-V codegen");
            assert!(!spv.is_empty(), "empty SPIR-V for {}", ep.name);

            let hlsl_opts = naga::back::hlsl::Options {
                shader_model: naga::back::hlsl::ShaderModel::V6_0,
                fake_missing_bindings: true,
                ..Default::default()
            };
            let hlsl_pipe = naga::back::hlsl::PipelineOptions {
                entry_point: Some((ep.stage, ep.name.clone())),
            };
            let mut hlsl = String::new();
            naga::back::hlsl::Writer::new(&mut hlsl, &hlsl_opts, &hlsl_pipe)
                .write(&module, &info, None)
                .expect("HLSL codegen");
            assert!(!hlsl.is_empty(), "empty HLSL for {}", ep.name);

            let glsl_opts = naga::back::glsl::Options {
                version: naga::back::glsl::Version::Embedded {
                    version: 300,
                    is_webgl: false,
                },
                ..Default::default()
            };
            let glsl_pipe = naga::back::glsl::PipelineOptions {
                shader_stage: ep.stage,
                entry_point: ep.name.clone(),
                multiview: None,
            };
            let mut glsl = String::new();
            let mut writer = naga::back::glsl::Writer::new(
                &mut glsl,
                &module,
                &info,
                &glsl_opts,
                &glsl_pipe,
                naga::proc::BoundsCheckPolicies::default(),
            )
            .expect("GLSL ES 300 init");
            writer.write().expect("GLSL ES 300 codegen");
            assert!(!glsl.is_empty(), "empty GLSL ES 300 for {}", ep.name);
        }
    }
}
