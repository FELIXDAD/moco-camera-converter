from pathlib import Path

if not bpy.app.background or bpy.data.filepath:
    raise RuntimeError("Expected a fresh background Blender instance")
for item in list(bpy.data.scenes):
    if item not in created:
        bpy.data.scenes.remove(item)
bpy.ops.wm.save_as_mainfile(filepath=str(Path(__file__).with_suffix(".blend")),
                           compress=True, relative_remap=False)
