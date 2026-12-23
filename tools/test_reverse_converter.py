"""Offline regression for a packaged converter (Windows EXE or macOS .app).

Uses disposable, synthetic data only. On macOS the converter refuses .aep, so
--ae is Windows only and the refusal itself is checked instead."""
import argparse
import copy
import hashlib
import json
from pathlib import Path
import platform
import subprocess
import sys
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[1]
MAC = sys.platform == "darwin"
HOME = [0, -45, 90, 0, 45, 0, 1000]
STEPS = [0, 0, 0, 0, 1, 2, 1, 0, 0, 0, 0]
HEADER = "[HEADER]\nGEAR_NOMINAL_VEL = 1.00\nNUM_EXT_JOINTS = 6\nDIG_OUT = 1 2 3 4\n[RECORDS]\n"


def synthetic():
    # Deliberately narrow fictitious ranges. Never read a real project or device profile here.
    return dict(schema="moco-pro-review-v1", machine_id="TEST-ONLY", controller_id="NONE",
                calibration_id="SYNTHETIC", mount_mm_deg=[-54, 0, 115, 180, 0, 180],
                payload_kg=1, coordinates="PRO_A0_E1_PLUS_Y_AE_1000", ae_sensor_mm=36,
                aux_mode="UNMAPPED_AND_DO_CONFIRMED_INACTIVE_ZERO", sample_hz=25,
                gear_nominal_vel=1, start=HOME, end=HOME,
                min=[x-1 for x in HOME], max=[x+1 for x in HOME], margin=[.1]*7,
                singular_clearance=[10]*3, velocity=[5]*9, acceleration=[200]*9,
                jerk=[10000]*9, max_chord_error_mm_deg=[.1, .01], approval=None,
                fiz=[dict(axis=4+i, source="external", curve=[], min=i+.5, max=i+1.5,
                          margin=.1, start=1+i, end=1+i, velocity=2, acceleration=100,
                          jerk=15000, interpolation_error=.01) for i in range(3)])


def row(i, step):
    return [i / 25, *HOME[:6], HOME[6]+step*.01, 0, 0,
            *(j+step*.01 for j in (1, 2, 3)), 0]


def exercise(exe, work, blender, ae):
    def run(ok, *cmd):
        res = subprocess.run([exe, *cmd], cwd=exe.parent, capture_output=True, timeout=750)
        assert (res.returncode == 0) == ok, (res.stdout.decode(), res.stderr.decode())

    reference = work / "synthetic.emily"
    reference.write_text(HEADER + "".join(" ".join(map(str, row(i, step))) + "\n"
                                         for i, step in enumerate(STEPS)) + "[END]\n", "ascii")
    hosts = ["--blender", blender]
    if ae:
        hosts += ["--ae", ae]
    run(True, "--convert", *hosts, "--blend", *(["--aep"] if ae else []), reference)

    def review(label, source, settings, *, write=True, exported=False, extra=()):
        out = work / label
        args = ["--reverse", *hosts, "--out", out, *extra]
        if settings:
            profile = work / "fixture.json"
            profile.write_text(json.dumps(settings), "utf-8")
            args += ["--profile", profile]
        if write:
            args += ["--emily"]
        before = hashlib.sha256(source.read_bytes()).digest()
        run(not write or exported, *args, source)
        assert hashlib.sha256(source.read_bytes()).digest() == before
        report = next(out.glob("*.check.txt")).read_text("utf-8-sig")
        files = list(out.glob("*.emily"))
        assert len(files) == int(exported), report
        preview = list(out.glob("*.preview.json"))
        assert len(preview) == 1, report
        data = json.loads(preview[0].read_bytes())
        if exported:
            text = files[0].read_text("ascii").split("[RECORDS]")[1].split("[END]")[0]
            rows = [list(map(float, line.split())) for line in text.strip().splitlines()]
            assert len(rows) == len(STEPS)
            for i, step in enumerate(STEPS):
                expected = row(i, step)
                assert len(rows[i]) == 14 and rows[i][8:] == expected[8:], (i, rows[i], expected)
                assert max(abs(x-y) for x, y in zip(rows[i][:8], expected[:8])) < .0002
        print("PASS", label, "written:", len(files), flush=True)
        return data

    def test_record(data):
        assert not data["problems"] and data["review_sha256"], data["problems"]
        return dict(reviewer="SYNTHETIC-TEST", collision_review_id="NO-HARDWARE",
                    sha256=data["review_sha256"])

    blend = reference.with_suffix(".blend")
    p = synthetic()
    assert review("no-profile", blend, None)["problems"]
    q = dict(p, fiz=[None]*3)
    assert len(review("unknown-columns", blend, q)["problems"]) >= 3
    q = copy.deepcopy(p)
    q["fiz"][0]["velocity"] = .01
    assert review("motor-limit", blend, q)["problems"]
    q = dict(p, velocity=[.01]*9)
    assert review("axis-limit", blend, q)["problems"]
    candidate = review("no-approval", blend, p)
    p["approval"] = test_record(candidate)
    review("no-export-request", blend, p, write=False)
    review("blend-roundtrip", blend, p, exported=True)
    bad = review("modified-profile", blend, dict(p, calibration_id="CHANGED"))
    assert bad["review_sha256"] != p["approval"]["sha256"]
    bad = review("modified-shot", blend, p, extra=["--shot", "1"])
    assert bad["review_sha256"] != p["approval"]["sha256"]

    # Re-save an equivalent file, then animate the three native optical properties.
    editor = work / "edit.py"
    editor.write_text(f"""
from pathlib import Path
import bpy
folder = Path(__file__).parent
scene = bpy.context.scene
scene['test_edit'] = 1
bpy.ops.wm.save_as_mainfile(filepath=str(folder / 'modified.blend'))
d = scene.camera.data
for frame, step in enumerate({STEPS!r}):
    for obj, prop, base in [(d.dof,'focus_distance',1), (d.dof,'aperture_fstop',2), (d,'lens',30)]:
        setattr(obj,prop,base+step*.01)
        obj.keyframe_insert(prop,frame=frame)
bpy.ops.wm.save_as_mainfile(filepath=str(folder / 'optical.blend'))
""", "utf-8")
    subprocess.run([blender, "--background", "--factory-startup", "--offline-mode",
                    "--disable-autoexec", "--python-exit-code", "1", blend, "--python", editor],
                   check=True, timeout=120)
    changed = review("modified-project", work / "modified.blend", p)
    assert changed["review_sha256"] and changed["review_sha256"] != p["approval"]["sha256"]
    optical = work / "optical.blend"
    assert review("missing-calibration", optical, p)["problems"]
    q = synthetic()
    for m, x in zip(q["fiz"], [1, 2, 30]):
        m.update(source="native", curve=[[x-.25, m["start"]-.25], [x+.25, m["start"]+.25]])
    q["approval"] = test_record(review("optical-review", optical, q, write=False))
    review("native-fiz", optical, q, exported=True)
    if MAC:
        # After Effects may be open with the user's work: it must never be started.
        fake = work / "project.aep"
        fake.write_bytes(b"RIFX")
        out = work / "ae-refused"
        run(False, "--reverse", "--ae", "/usr/bin/true", "--rail", "1000", "--out", out, fake)
        run(False, "--convert", "--ae", "/usr/bin/true", "--aep", "--out", out, reference)
        assert "独立" in next(out.glob("*.check.txt")).read_text("utf-8-sig")
        assert not list(out.glob("*.aep")) and not list(out.glob("*.emily"))
        print("PASS ae-refused", flush=True)
    if ae:
        aep = reference.with_suffix(".aep")
        p["approval"] = test_record(review("ae-review", aep, p, write=False))
        review("ae-roundtrip", aep, p, exported=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("blender", type=Path)
    parser.add_argument("--ae", type=Path)
    parser.add_argument("--edition", choices=["Camera", "PRO"], default="Camera")
    args = parser.parse_args()
    if MAC and args.ae:
        parser.error("macOS 版不直接读写 .aep")
    system = f"macOS-{platform.machine()}" if MAC else "Windows-x64"
    stem = f"MoCo-Converter-{args.edition}-{system}"
    archive = ROOT / "dist" / (stem + ".zip")
    with tempfile.TemporaryDirectory() as folder, tempfile.TemporaryDirectory() as empty:
        if MAC:
            subprocess.run(["ditto", "-x", "-k", archive, empty], check=True)
            binary = next(Path(empty).glob("*/*.app")) / "Contents/MacOS/moco-converter"
        else:
            with zipfile.ZipFile(archive) as z:
                binary = Path(z.extract(stem + ".exe", empty))
        exercise(binary, Path(folder), args.blender.resolve(), args.ae)
