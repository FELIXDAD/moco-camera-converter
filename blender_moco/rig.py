"""Materialize the solver output as ordinary, editable Blender objects."""
import math
from pathlib import Path

import bpy
from mathutils import Vector, Matrix


PARTS = ("PRO", "A0", "A1", "A2", "A3", "A4", "A5", "A6", "Mount")
# Link offsets in the prefab's rest pose, converted into X-forward, Z-up metres.
OFFSETS = (
    (0, 0, -.637), (0, 0, .637), (0, 0, .168346), (.175, 0, .406654),
    (0, 0, 1.290), (.331306, 0, .050), (.703694, 0, 0), (.185, 0, 0), (0, 0, 0),
)
# Euler component, direction, rest offset in degrees.
JOINTS = ((2, -1, 0), (1, 1, 90), (1, 1, -90), (0, -1, 0), (1, 1, 0), (0, -1, 0))
VIEW_TARGET = (.52, 1.28, .36)
VIEW_OFFSET = (3.5, 6., 3.3)
PALETTE = {
    "Graphite": (.067, .086, .111, 1),
    "Steel": (.31, .36, .41, 1),
    "Porcelain": (.76, .81, .83, 1),
    "Amber": (1., .26, .034, 1),
    "Path": (.01, .78, .93, 1),
}
PART_COLORS = (
    "Graphite", "Steel", "Porcelain", "Porcelain", "Amber",
    "Porcelain", "Graphite", "Steel", "Graphite",
)


def library(folder):
    meshes = {m.get("moco_pro_part"): m for m in bpy.data.meshes if "moco_pro_part" in m}
    if not all(name in meshes for name in PARTS):
        with bpy.data.libraries.load(str(Path(folder) / "pro.blend"), link=False) as (src, dst):
            dst.meshes = [f"Moco.Pro.{name}" for name in PARTS]
        for mesh in dst.meshes:
            if mesh is None:
                raise ValueError("PRO 模型库不完整")
            meshes[mesh["moco_pro_part"]] = mesh
    return meshes


def paint(data, color):
    if data.materials:
        return
    name = "MoCo · " + color
    mat = bpy.data.materials.get(name)
    if mat is None:
        mat = bpy.data.materials.new(name)
        mat.diffuse_color = PALETTE[color]
        mat.metallic = .55 if color == "Steel" else .18
        mat.roughness = .35
    data.materials.append(mat)


def curves(obj, frames, channels):
    """Create one action per animated object, independent of user keying preferences."""
    action = bpy.data.actions.new("PRO · " + obj.name)
    slot = action.slots.new("CAMERA" if isinstance(obj, bpy.types.Camera) else "OBJECT", obj.name)
    obj.animation_data_create()
    obj.animation_data.action = action
    obj.animation_data.action_slot = slot
    strip = action.layers.new("Motion").strips.new(type="KEYFRAME")
    bag = strip.channelbag(slot, ensure=True)
    for path, index, values in channels:
        fc = bag.fcurves.new(path, index=index)
        fc.keyframe_points.add(len(frames))
        coords = [v for point in zip(frames, values, strict=True) for v in point]
        fc.keyframe_points.foreach_set("co", coords)
        for key in fc.keyframe_points:
            key.interpolation = "CONSTANT" if path == '["Digital"]' else "LINEAR"
        fc.update()


def add(collection, name, data, position=(0, 0, 0), parent=None):
    obj = bpy.data.objects.new(name, data)
    collection.objects.link(obj)
    obj.parent = parent
    obj.location = position
    return obj


def box(collection, name, center, size, color, parent=None):
    mesh = bpy.data.meshes.new(name)
    vertices = [tuple((.5 if i & (1 << j) else -.5) * size[j] for j in range(3))
                for i in range(8)]
    mesh.from_pydata(vertices, [], [(0, 2, 3, 1), (4, 5, 7, 6), (0, 1, 5, 4),
                                    (2, 6, 7, 3), (1, 3, 7, 5), (0, 4, 6, 2)])
    paint(mesh, color)
    obj = add(collection, name, mesh, center, parent)
    bevel = obj.modifiers.new("Edge", "BEVEL")
    bevel.width = min(size) * .09
    bevel.segments = 3
    return obj


def rail(collection, samples):
    low = min(0., min(s["axes"][6] for s in samples) / 1000.)
    high = max(2.588, max(s["axes"][6] for s in samples) / 1000.)
    middle, length = (low + high) / 2, high - low + 1.2
    box(collection, "E1 · Bed", (0, middle, -.754), (1.14, length, .15), "Graphite")
    for x in (-.44, .44):
        box(collection, "E1 · Rail", (x, middle, -.658), (.082, length, .042), "Steel")
    for y in (low - .56, high + .56):
        box(collection, "E1 · End", (0, y, -.646), (1.08, .08, .076), "Amber")


def trace(collection, samples):
    if len(samples) < 2:
        return
    data = bpy.data.curves.new("TCP · Reference", "CURVE")
    data.dimensions = "3D"
    data.bevel_depth = .006
    data.bevel_resolution = 3
    line = data.splines.new("POLY")
    line.points.add(len(samples) - 1)
    line.points.foreach_set("co", [v for s in samples for v in (*s["xyz_m"], 1.)])
    paint(data, "Path")
    obj = add(collection, "TCP · Imported path", data)
    obj.hide_select = True
    obj.hide_render = True


def shading(style):
    style.light = "STUDIO"
    style.studio_light = "paint.sl"
    style.color_type = "MATERIAL"
    style.show_cavity = True
    style.cavity_type = "BOTH"
    style.curvature_ridge_factor = 1.25
    style.curvature_valley_factor = 1.25
    style.show_object_outline = False


def frame_view(context):
    for area in context.screen.areas:
        if area.type == "VIEW_3D":
            space = area.spaces.active
            region = space.region_3d
            region.view_location = VIEW_TARGET
            region.view_distance = 5.6
            region.view_rotation = (-Vector(VIEW_OFFSET)).to_track_quat("-Z", "Y")
            region.view_perspective = "ORTHO"
            space.overlay.show_relationship_lines = False
            space.overlay.show_floor = False
            space.overlay.show_axis_x = False
            space.overlay.show_axis_y = False
            space.shading.type = "SOLID"
            shading(space.shading)


def build(scene, shot, source, fps, meshes):
    samples = shot["samples"]
    frames = [s["frame"] for s in samples]
    scene["moco_source"] = source
    scene["moco_warnings"] = "\n".join(shot["warnings"])
    scene["moco_samples"] = len(samples)
    scene["moco_channels"] = ("E1,E2,E3,E4,E5,E6,Digital" if source == "EMILY"
                              else "E1,Focus,Iris,Zoom" if shot["fiz"] else "E1")
    scene["moco_key_error_mm"] = shot["max_key_error_mm"]
    scene.render.fps = fps
    scene.render.fps_base = 1
    scene.frame_start = frames[0]
    scene.frame_end = max(frames[-1], max((k[0] for k in shot["fiz"]), default=0))
    scene.unit_settings.system = "METRIC"
    scene.render.engine = "BLENDER_WORKBENCH"
    shading(scene.display.shading)
    scene.world = bpy.data.worlds.new("MoCo · Studio")
    scene.world.color = (.034, .042, .06)

    arm = bpy.data.collections.new("01   PRO  /  A1 – A6")
    guide = bpy.data.collections.new("02   E1  /  Reference")
    optics = bpy.data.collections.new("03   Camera  /  FIZ")
    for group in (arm, guide, optics):
        scene.collection.children.link(group)
    rail(guide, samples)
    trace(guide, samples)
    links = []
    for i, name in enumerate(PARTS):
        paint(meshes[name], PART_COLORS[i])
        obj = add(arm, name, meshes[name], OFFSETS[i], links[-1] if links else None)
        obj["moco_link"] = name
        obj.lock_scale = (True,) * 3
        obj.lock_location = (True, i != 0, True)
        obj.lock_rotation = (True,) * 3
        links.append(obj)
    carriage = links[0]
    channels = [("location", 1, [s["axes"][6] / 1000 for s in samples])]
    if source == "EMILY":
        for j, name in enumerate(("E2", "E3", "E4", "E5", "E6", "Digital")):
            carriage[name] = 0.
            channels.append((f'["{name}"]', 0, [s["extra"][j] for s in samples]))
    curves(carriage, frames, channels)
    for i, (component, sign, offset) in enumerate(JOINTS):
        joint = links[i + 2]
        joint.lock_rotation[component] = False
        angles = [math.radians(sign * s["axes"][i] + offset) for s in samples]
        curves(joint, frames, [("rotation_euler", component, angles)])

    # Camera forward +X, up +Z in the recorded tool frame; optical orientation
    # and focal length remain provisional pending physical camera calibration.
    camera = add(optics, "MoCo · Camera", bpy.data.cameras.new("Preview · 35 mm"),
                 (.115, 0, .054), links[7])
    camera.rotation_euler = Matrix(((0, -1, 0), (-1, 0, 0), (0, 0, -1))).to_euler()
    camera.data.lens = 35.
    camera.data.display_size = .095
    camera.data.clip_start = .01
    scene.camera = camera
    box(optics, "Body", (0, 0, .125), (.14, .132, .12), "Graphite", camera)
    box(optics, "Lens", (0, 0, .034), (.086, .086, .066), "Steel", camera)
    box(optics, "Lens ring", (0, 0, .01), (.09, .09, .012), "Amber", camera)
    if shot["fiz"]:
        lens_channels = []
        for i, name in enumerate(("Focus", "Iris", "Zoom")):
            camera[name] = 0.
            lens_channels.append((f'["{name}"]', 0, [k[1][i] for k in shot["fiz"]]))
        curves(camera, [k[0] for k in shot["fiz"]], lens_channels)
    for frame, label in shot["keys"]:
        scene.timeline_markers.new(f"{label}  {frame}", frame=frame)
    for frame, _ in shot["fiz"]:
        scene.timeline_markers.new("FIZ", frame=frame)
    for s in samples:
        if not 0 <= s["axes"][6] <= 2588:
            scene.timeline_markers.new("E1 · 超出历史参考范围", frame=s["frame"])
            break
    scene.frame_set(scene.frame_start)
