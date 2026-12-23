"""MoCo camera-only import. Run in Blender's Text Editor."""
import bpy
import json

data = json.loads(CAMERA_JSON)
created = []
for shot in data["shots"]:
    scene = bpy.data.scenes.new(shot["name"])
    created.append(scene)
    scene.render.fps = 25
    scene.render.resolution_percentage = 100
    scene.render.resolution_x = data["width"]
    scene.render.resolution_y = data["height"]
    scene.unit_settings.system = "METRIC"
    scene.frame_start = shot["first"]
    scene.frame_end = shot["first"] + len(shot["samples"]) - 1
    lens = bpy.data.cameras.new("MoCo")
    lens.lens = data["lens"]
    lens.sensor_fit = "HORIZONTAL"
    lens.sensor_width = data["sensor"]
    lens.clip_start = 0.01
    cam = bpy.data.objects.new("MoCo Camera", lens)
    scene.collection.objects.link(cam)
    scene.camera = cam
    cam.rotation_mode = "QUATERNION"
    cam["moco_seed"] = shot["context"][0][:7]
    names = ("E1", "Focus", "Iris", "Zoom", "E2", "E3", "E4", "E5", "E6", "Digital")
    scene["moco_channels"] = ",".join(name for name, value in zip(names, shot["context"][0][6:])
                                      if value is not None)
    for frame, row in enumerate(shot["samples"], shot["first"]):
        cam.location = row[:3]
        cam.rotation_quaternion = row[3:]
        cam.keyframe_insert("location", frame=frame)
        cam.keyframe_insert("rotation_quaternion", frame=frame)
        for name, value in zip(names, shot["context"][frame-shot["first"]][6:]):
            if value is not None:
                cam[name] = float(value)
                cam.keyframe_insert(f'["{name}"]', frame=frame)
    for frame, name in shot["markers"]:
        scene.timeline_markers.new(name, frame=frame)
    scene.frame_set(scene.frame_start)
bpy.context.window.scene = created[0]
