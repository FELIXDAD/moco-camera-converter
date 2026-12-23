import json

folder = Path(__file__).parent
data = json.loads((folder / "rig.json").read_text("utf-8"))
meshes = library(folder)
created = []
for shot in data["scenes"]:
    scene = bpy.data.scenes.new(shot["title"])
    created.append(scene)
    build(scene, shot, data["source"], 25, meshes)
    scene.render.resolution_x = data["width"]
    scene.render.resolution_y = data["height"]
    scene.render.resolution_percentage = 100
    scene.camera.data.lens = data["lens"]
    scene.camera.data.name = f"MoCo · {data['lens']:g} mm"
    scene.camera.data.sensor_fit = "HORIZONTAL"
    scene.camera.data.sensor_width = data["sensor"]
bpy.context.window.scene = created[0]
frame_view(bpy.context)
