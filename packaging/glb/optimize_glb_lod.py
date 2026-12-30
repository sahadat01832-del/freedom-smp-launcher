#!/usr/bin/env python3
"""Headless Blender (bpy) Auto-LOD optimizer for Freedom SMP 3D .glb models.

Input:  one raw .glb file (URL downloaded by the workflow before this script runs).
Output: low.glb / med.glb / high.glb in the output folder plus SHA-256 checksums.

Per tier the script:
  * decimates geometry to max_tris (6000 / 18000 / 35000),
  * bakes/caps textures to tex_px (512 / 1024 / 2048),
  * keeps at most 64 GPU-safe joint bones, preserving the humanoid core bones
    (Hips / Spine / Chest / Neck / Head / Arms / Legs) and remapping extra
    hair / skirt / accessory bones to their nearest kept parent,
  * normalizes the model to 1.80 Minecraft blocks tall with feet at Y = 0.

Usage:
  blender --background --python packaging/glb/optimize_glb_lod.py -- \\
      --input raw.glb --out out/ --id chisa [--tiers low,med,high]
"""
import argparse
import hashlib
import json
import math
import os
import sys

try:
    import bpy
except ImportError:  # allow syntax/unit checks outside Blender
    bpy = None

TIERS = {
    "low": {"max_tris": 6000, "tex_px": 512, "max_bones": 64},
    "med": {"max_tris": 18000, "tex_px": 1024, "max_bones": 64},
    "high": {"max_tris": 35000, "tex_px": 2048, "max_bones": 64},
}

CORE_BONE_KEYS = (
    "hip", "pelvis", "root", "spine", "chest", "neck", "head",
    "arm", "shoulder", "clavicle", "hand", "wrist",
    "leg", "thigh", "calf", "shin", "foot", "ankle", "toe",
)


def parse_args():
    argv = sys.argv
    if "--" in argv:
        argv = argv[argv.index("--") + 1:]
    else:
        argv = []
    p = argparse.ArgumentParser()
    p.add_argument("--input", required=True)
    p.add_argument("--out", required=True)
    p.add_argument("--id", default="model")
    p.add_argument("--tiers", default="low,med,high")
    return p.parse_args(argv)


def reset_scene():
    bpy.ops.wm.read_factory_settings(use_empty=True)


def import_glb(path):
    bpy.ops.import_scene.gltf(filepath=path)


def armature_objects():
    return [o for o in bpy.data.objects if o.type == "ARMATURE"]


def mesh_objects():
    return [o for o in bpy.data.objects if o.type == "MESH"]


def is_core_bone(name):
    low = name.lower().replace(".", "_").replace("-", "_")
    return any(k in low for k in CORE_BONE_KEYS)


def prune_bones(max_bones):
    """Remap excess bones to the nearest kept core/parent bone (armature only)."""
    extras = []
    core_bones = []
    for arm in armature_objects():
        bones = list(arm.data.bones)
        if len(bones) <= max_bones:
            return
        for b in bones:
            if is_core_bone(b.name):
                core_bones.append(b.name)
        # Keep all core bones first (up to max_bones), then closest ancestors.
        keep = set(core_bones[: max(8, max_bones - 8)])
        changed = True
        while changed and len(keep) < max_bones:
            changed = False
            for b in bones:
                if b.name in keep:
                    continue
                if b.parent and b.parent.name in keep:
                    keep.add(b.name)
                    changed = True
        # If still under budget (core skeleton shorter), keep remaining bones by depth.
        for b in sorted(bones, key=lambda x: len(x.parent_recursive)):
            if len(keep) >= max_bones:
                break
            keep.add(b.name)
        for b in bones:
            if b.name not in keep:
                extras.append((b.name, b.parent.name if b.parent else None))
        # Vertex groups of removed bones merge into their nearest kept ancestor.
        for obj in mesh_objects():
            if obj.find_armature() != arm:
                continue
            for old, parent in extras:
                vg_old = obj.vertex_groups.get(old)
                if vg_old is None:
                    continue
                target = old
                cur = parent
                while cur and cur not in keep:
                    par = arm.data.bones.get(cur)
                    cur = par.parent.name if par and par.parent else None
                target = cur or (next(iter(keep), old))
                vg_new = obj.vertex_groups.get(target)
                if vg_new is None:
                    vg_new = obj.vertex_groups.new(name=target)
                for v in obj.data.vertices:
                    try:
                        w = vg_old.weight(v.index)
                    except RuntimeError:
                        w = 0.0
                    if w > 0.0:
                        vg_new.add([v.index], w, "ADD")
                obj.vertex_groups.remove(vg_old)


def normalize_height(target_height=1.75):
    """Scale + move root so total mesh height (Blender Z-up -> glTF Y-up) is target_height and feet sit at Z = 0."""
    meshes = mesh_objects()
    if not meshes:
        return
    bpy.context.view_layer.update()
    min_z = float("inf")
    max_z = float("-inf")
    from mathutils import Vector
    for obj in meshes:
        for corner in obj.bound_box:
            co = obj.matrix_world @ Vector(corner)
            min_z = min(min_z, co.z)
            max_z = max(max_z, co.z)
    if not math.isfinite(min_z) or max_z <= min_z:
        return
    scale = target_height / (max_z - min_z)
    for obj in bpy.data.objects:
        if obj.parent is None:
            obj.location.z -= min_z * scale
            obj.scale = tuple(s * scale for s in obj.scale)
    bpy.context.view_layer.update()


def decimate_meshes(max_tris):
    meshes = mesh_objects()
    if not meshes:
        return
    total_tris = 0
    for obj in meshes:
        obj.data.calc_loop_triangles()
        total_tris += len(obj.data.loop_triangles)
    if total_tris <= max_tris or total_tris <= 0:
        return
    ratio = max(0.01, min(1.0, max_tris / float(total_tris)))
    for obj in meshes:
        if len(obj.data.polygons) < 32:
            continue
        mod = obj.modifiers.new(name="FreedomLOD", type="DECIMATE")
        mod.decimate_type = "COLLAPSE"
        mod.ratio = ratio
        bpy.context.view_layer.objects.active = obj
        obj.select_set(True)
        try:
            bpy.ops.object.modifier_apply(modifier=mod.name)
        except Exception as exc:
            print(f"[LOD] modifier_apply skipped for {obj.name}: {exc}")
        obj.select_set(False)


def cap_textures(tex_px):
    for img in bpy.data.images:
        if img is None or img.size[0] == 0 or img.size[1] == 0:
            continue
        w, h = img.size
        if max(w, h) <= tex_px:
            continue
        scale = tex_px / float(max(w, h))
        nw = max(1, int(w * scale))
        nh = max(1, int(h * scale))
        try:
            img.scale(nw, nh)
            img.pack()
        except Exception as exc:
            print(f"[LOD] texture resize skipped for {img.name}: {exc}")


def export_tier(tier, tier_cfg, out_dir, model_id):
    reset_scene()
    import_glb(ARGS.input)
    prune_bones(int(tier_cfg["max_bones"]))
    normalize_height(1.80)
    decimate_meshes(int(tier_cfg["max_tris"]))
    cap_textures(int(tier_cfg["tex_px"]))
    out_path = os.path.join(out_dir, f"{model_id}_{tier}.glb")
    bpy.ops.export_scene.gltf(
        filepath=out_path,
        export_format="GLB",
        export_yup=True,
        export_apply=False,
        export_animations=True,
        export_skins=True,
        export_morph=False,
        export_texture_dir="",
        export_keep_originals=False,
    )
    with open(out_path, "rb") as fh:
        data = fh.read()
    sha = hashlib.sha256(data).hexdigest()
    return out_path, sha, len(data)


def main():
    if bpy is None:
        raise SystemExit("This script must run inside Blender (bpy).")
    os.makedirs(ARGS.out, exist_ok=True)
    manifest_fragment = {"id": ARGS.id, "lod": {}}
    checksum_lines = []
    for tier in [t.strip() for t in ARGS.tiers.split(",") if t.strip()]:
        cfg = TIERS[tier]
        path, sha, nbytes = export_tier(tier, cfg, ARGS.out, ARGS.id)
        manifest_fragment["lod"][tier] = {
            "file": os.path.basename(path),
            "sha256": sha,
            "size_bytes": nbytes,
            **cfg,
        }
        checksum_lines.append(f"{sha}  {os.path.basename(path)}")
        print(f"[LOD] {tier}: {path} {nbytes} bytes sha256={sha}")
    with open(os.path.join(ARGS.out, f"{ARGS.id}_lod.json"), "w", encoding="utf-8") as fh:
        json.dump(manifest_fragment, fh, indent=2)
    with open(os.path.join(ARGS.out, f"{ARGS.id}_sha256.txt"), "w", encoding="utf-8") as fh:
        fh.write("\n".join(checksum_lines) + "\n")


if __name__ == "__main__":
    ARGS = parse_args()
    main()
