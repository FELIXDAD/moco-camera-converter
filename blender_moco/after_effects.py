"""Blender perspective camera -> self-contained After Effects ExtendScript."""
import json
import math
from pathlib import Path

from mathutils import Matrix

from . import camera


# Blender X right, Y depth, Z up -> AE X right, Y down, Z depth.
WORLD = Matrix(((1, 0, 0), (0, 0, -1), (0, 1, 0)))
# A Blender camera looks down -Z with Y up. AE looks down +Z with Y down.
LOCAL = Matrix.Diagonal((1., -1., -1.))


def shot(context, pixels_per_metre):
    scene = context.scene
    render = scene.render
    width = render.resolution_x * render.resolution_percentage // 100
    height = render.resolution_y * render.resolution_percentage // 100
    fps = render.fps / render.fps_base
    if not (4 <= width <= 30000 and 4 <= height <= 30000 and 1 <= fps <= 99):
        raise ValueError("AE 要求边长 4–30000 像素，帧率 1–99 fps")
    if render.pixel_aspect_x != render.pixel_aspect_y or render.use_border or render.use_multiview:
        raise ValueError("请使用方形像素、完整画幅和单视图渲染")
    samples = []
    previous = None

    def record(frame, cam, graph, scale):
        nonlocal previous
        projection = cam.calc_matrix_camera(graph, x=width, y=height)
        if abs(projection[0][2]) > 1e-6 or abs(projection[1][2]) > 1e-6:
            raise ValueError(f"第 {frame} 帧有镜头偏移，AE 单节点相机无法直接还原")
        zoom = projection[0][0] * width / 2
        if not 1 <= zoom <= 1000000:
            raise ValueError(f"第 {frame} 帧的缩放超出 AE 范围")
        world = cam.matrix_world
        x, y, z = WORLD @ world.translation * (scale * pixels_per_metre)
        rotation = WORLD @ world.to_quaternion().to_matrix() @ LOCAL
        # AE Orientation evaluates Rx * Ry * Rz. Pick a compatible Euler branch
        # near the last sample instead of introducing artificial full turns.
        previous = (rotation.to_euler("ZYX", previous) if previous is not None
                    else rotation.to_euler("ZYX"))
        values = [width / 2 + x, height / 2 + y, z, *map(math.degrees, previous), zoom]
        samples.append([round(v, 7) for v in values])

    camera.capture(context, record)
    return {
        "name": scene.name, "width": width, "height": height, "fps": fps,
        "first": scene.frame_start, "samples": samples, "ppm": pixels_per_metre,
        "markers": [[m.frame - scene.frame_start, m.name] for m in scene.timeline_markers
                    if scene.frame_start <= m.frame <= scene.frame_end],
    }


def export(context, scenes, path, pixels_per_metre=1000.):
    if not scenes:
        raise ValueError("没有可导出的场景")
    active = context.window.scene
    shots = []
    try:
        for scene in scenes:
            if scene != context.window.scene:
                context.window.scene = scene
            try:
                shots.append(shot(context, pixels_per_metre))
            except ValueError as exc:
                raise ValueError(f"{scene.name}：{exc}") from exc
    finally:
        if context.window.scene != active:
            context.window.scene = active
    # Embed literals: no JSON library, sidecar files or file-write permission
    # required in AE. ASCII escapes keep non-English names portable.
    data = ",\n".join(json.dumps(s, ensure_ascii=True, allow_nan=False, separators=(",", ":"))
                      for s in shots)
    Path(path).write_text(SCRIPT.replace("/*SHOTS*/", data), encoding="ascii")
    return shots


SCRIPT = r"""// MoCo Preview | File > Scripts > Run Script File
// One native, unparented camera per comp. No footage or external files needed.
(function (shots) {
    if (!app.project) app.newProject();
    var folder, comps = [];
    function keys(prop, times, values) {
        prop.setValuesAtTimes(times, values);
        for (var k = 1; k <= prop.numKeys; k++) {
            prop.setInterpolationTypeAtKey(k, KeyframeInterpolationType.LINEAR,
                                          KeyframeInterpolationType.LINEAR);
        }
    }
    function build(s) {
        var c = app.project.items.addComp(s.name, s.width, s.height, 1,
                                          s.samples.length / s.fps, s.fps);
        comps.push(c);
        c.parentFolder = folder;
        c.duration = s.samples.length * c.frameDuration;
        if (typeof c.displayStartFrame !== "undefined") c.displayStartFrame = s.first;
        c.comment = "Blender frame " + s.first + " | " + s.ppm + " px/m | X, -Z, Y";
        var cam = c.layers.addCamera("MoCo | Camera", [s.width/2, s.height/2]);
        cam.autoOrient = AutoOrientType.NO_AUTO_ORIENT;
        cam.startTime = cam.inPoint = 0;
        cam.outPoint = c.duration;
        var tr = cam.property("ADBE Transform Group");
        var opts = cam.property("ADBE Camera Options Group");
        opts.property("ADBE Camera Depth of Field").setValue(0);
        var times = [], positions = [], angles = [], zoom = [];
        for (var i = 0; i < s.samples.length; i++) {
            var row = s.samples[i];
            times.push(i * c.frameDuration);
            positions.push(row.slice(0, 3));
            angles.push(row.slice(3, 6));
            zoom.push(row[6]);
        }
        var pos = tr.property("ADBE Position");
        if (pos.dimensionsSeparated) pos.dimensionsSeparated = false;
        keys(pos, times, positions);
        keys(tr.property("ADBE Orientation"), times, angles);
        keys(opts.property("ADBE Camera Zoom"), times, zoom);
        if (s.context) {
            c.comment += " | MoCoV1:" + s.layout;
            var track = cam.property("ADBE Marker");
            for (var m = 0; m < s.context.length; m++) {
                track.setValueAtTime(times[m], new MarkerValue("MoCoV1:" + s.context[m].join(",")));
            }
        }
        for (var j = 0; j < s.markers.length; j++) {
            var mark = s.markers[j], time = mark[0] * c.frameDuration;
            var prop = c.markerProperty, label = mark[1];
            if (prop.numKeys) {
                var k = prop.nearestKeyIndex(time);
                if (Math.abs(prop.keyTime(k) - time) < 0.00001)
                    label = prop.keyValue(k).comment + " / " + label;
            }
            prop.setValueAtTime(time, new MarkerValue(label));
        }
    }
    app.beginUndoGroup("MoCo | Import Cameras");
    try {
        folder = app.project.items.addFolder("MoCo | Cameras");
        for (var i = 0; i < shots.length; i++) build(shots[i]);
        if (!$.global.mocoBatch) comps[0].openInViewer();
    } catch (error) {
        for (var n = comps.length - 1; n >= 0; n--) comps[n].remove();
        if (folder) folder.remove();
        throw error;
    } finally {
        app.endUndoGroup();
    }
})([
/*SHOTS*/
]);
"""
