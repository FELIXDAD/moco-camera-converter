"""Read one evaluated scene from a fresh background process, without saving."""
import json
import math
from pathlib import Path

import bpy
from mathutils import Matrix


folder = Path(__file__).parent


def capture(path, shot):
    if not bpy.app.background or bpy.data.filepath:
        raise ValueError("需要全新的 Blender 后台进程")
    bpy.ops.wm.open_mainfile(filepath=path, load_ui=False, use_scripts=False)
    if not bpy.data.filepath or bpy.app.autoexec_fail:
        raise ValueError("打开失败或场景依赖被禁用的脚本，请先烘焙相机")
    scenes = sorted((s for s in bpy.data.scenes if s.camera), key=lambda s: s.name)
    if not scenes:
        raise ValueError("没有设置场景相机")
    if not shot and len(scenes) == 1:
        shot = 1
    if not 1 <= shot <= len(scenes):
        raise ValueError("请填写镜头序号：" + "；".join(
            f"{i}  {s.name}" for i, s in enumerate(scenes, 1)))
    scene = scenes[shot-1]
    bpy.context.window.scene = scene
    cam = scene.camera
    start, end = scene.frame_start, scene.frame_end
    fps = scene.render.fps / scene.render.fps_base
    if abs(fps-25) > 1e-6 or start < 0 or not 1 <= end-start+1 <= 5000:
        raise ValueError("仅支持 25 fps、非负起始帧、最多 5000 帧的相机")
    if scene.render.frame_map_old != scene.render.frame_map_new or scene.render.use_multiview:
        raise ValueError("请先烘焙时间重映射或多视图")
    scale = scene.unit_settings.scale_length if scene.unit_settings.system != "NONE" else 1.
    objects = [o for o in scene.objects if "moco_link" in o]
    links = {o["moco_link"]: o for o in objects}
    if objects and (len(objects) != 9 or set(links) != {"PRO", "Mount", *(f"A{i}" for i in range(7))}
                    or scale != 1. or links["PRO"].parent):
        raise ValueError("PRO 层级、单位或底座与原始预演不符")
    seed, lens, frames = None, [], []
    if not links and "moco_seed" in cam:
        seed = list(cam["moco_seed"])
    expected = set(scene.get("moco_channels", "").split(",")) - {""}
    if scene.get("moco_source") == "EMILY":
        expected.update(("E1", "E2", "E3", "E4", "E5", "E6", "Digital"))
    if links and any("Focus" in o for o in scene.objects if o.type == "CAMERA"):
        expected.update(("Focus", "Iris", "Zoom"))
    if "E1" in expected and not links and seed is None:
        raise ValueError("原始 E1 或起始关节信息丢失，请恢复原始轨道")
    for i in range((end-start)*4+1):
        scene.frame_set(start+i//4, subframe=i%4/4.)
        if scene.camera != cam or bpy.app.autoexec_fail:
            raise ValueError("检测到切机或被禁用的驱动，请先烘焙为单相机")
        graph = bpy.context.evaluated_depsgraph_get()
        evaluated = cam.evaluated_get(graph)
        data = evaluated.data
        if data.type != "PERSP" or data.shift_x or data.shift_y:
            raise ValueError("仅支持无偏移的透视相机")
        if not i:
            optics = (data.sensor_width, data.sensor_height, data.sensor_fit)
        if optics != (data.sensor_width, data.sensor_height, data.sensor_fit) or data.dof.focus_object:
            raise ValueError("请先烘焙对焦距离并固定传感器画幅")
        rail = 0.
        base = evaluated
        if links:
            base = links["PRO"].evaluated_get(graph)
            origin = base.matrix_world.translation
            if (abs(origin.x) > 1e-6 or abs(origin.z + .637) > 1e-6 or
                    any((a-b).length > 1e-6 for a, b in zip(base.matrix_world.to_3x3(), Matrix.Identity(3)))):
                raise ValueError("PRO 底座偏移、旋转或缩放与地轨标定不符")
            rail = base.matrix_world.translation.y * 1000
            if not i:
                axes = ((2,-1,0), (1,1,90), (1,1,-90), (0,-1,0), (1,1,0), (0,-1,0))
                seed = [(math.degrees(links[f"A{j}"].evaluated_get(graph).rotation_euler[k])-bias)*sign
                        for j, (k, sign, bias) in enumerate(axes, 1)] + [rail]
        elif seed is not None:
            rail = evaluated["E1"]
        for name in expected - {"E1"}:
            owner = evaluated if name in ("Focus", "Iris", "Zoom") else base
            if name not in owner:
                raise ValueError(f"原始 {name} 轨道丢失，请恢复后重新预检")
        lens.append([data.dof.focus_distance * scale, data.dof.aperture_fstop, data.lens,
                     *(evaluated.get(k) for k in ("Focus", "Iris", "Zoom")),
                     *(base.get(k) for k in ("E2", "E3", "E4", "E5", "E6", "Digital"))])
        matrix = evaluated.matrix_world
        basis = matrix.to_3x3()
        frames.append([*(matrix.translation * scale), *basis.col[0], *basis.col[1], *basis.col[2], rail])
    return dict(name=scene.name, first=start, fps=fps, seed=seed, lens=lens, frames=frames)


try:
    sample = capture(INPUT_PATH, SHOT_INDEX)
    (folder / "take.json").write_text(json.dumps(sample, allow_nan=False), encoding="utf-8")
except Exception as exc:
    (folder / "error.txt").write_text(str(exc), encoding="utf-8")
    raise
