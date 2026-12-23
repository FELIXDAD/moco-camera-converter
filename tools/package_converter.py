"""Build the distributions from an explicit allow-list of files.

Windows: a single portable EXE per edition, zipped with its documents.
macOS: `MoCo 运镜转换器.app` (camera-only unless build/pro.blend is licensed and
present), ad-hoc signed, zipped with the same documents."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import plistlib
import shutil
import subprocess
import sys
import tempfile
import zipfile
from html.parser import HTMLParser


ROOT = Path(__file__).resolve().parents[1]
DIST = ROOT / "dist"
MAC = sys.platform == "darwin"
ARCH = {"arm64": "aarch64", "x86_64": "x86_64"}[platform.machine()] if MAC else "x86_64"
TARGET = f"{ARCH}-apple-darwin" if MAC else "x86_64-pc-windows-msvc"
SYSTEM = f"macOS-{platform.machine()}" if MAC else "Windows-x64"
APP = "MoCo 运镜转换器.app"
BUNDLE_ID = "com.moco-converter.app"
MIN_MACOS = "11.0"
CARGO = ["--manifest-path", "converter/Cargo.toml", "--frozen"]


def output(*command):
    return subprocess.check_output(command, cwd=ROOT).decode("utf-8").strip()


def windows_text(text):
    return (text.strip() + "\n").replace("\r\n", "\n").replace("\n", "\r\n").encode("utf-8-sig")


def license_text(folder, names):
    files = {f.name.lower(): f for f in folder.iterdir()}
    for name in names:
        for key in (name, name + ".md", name + ".txt"):
            if key in files:
                return files[key].read_text("utf-8").strip()


def notices(packages, docs):
    sections = ["Third-party notices | MoCo Converter\n"
                "These notices apply to the named components only."]
    apache = (docs / "licenses/Apache-2.0.txt").read_text("utf-8").strip()
    mit = (docs / "licenses/MIT.txt").read_text("utf-8").strip()
    for p in sorted(packages, key=lambda p: p["name"]):
        if not p["source"]:
            continue
        folder = Path(p["manifest_path"]).parent
        offered = p["license"] or ""
        # Take the first licence this project can meet with a notice file alone.
        if "MIT" in offered:
            chosen, text = "MIT", license_text(folder, ("license-mit", "license"))
            if not text:
                # A few crates publish no licence file; name their authors on the standard text.
                holders = ", ".join(p["authors"]) or f"the {p['name']} contributors"
                text = mit.replace("<year> <copyright holders>", holders)
        elif "Apache-2.0" in offered:
            chosen = "Apache-2.0"
            text = license_text(folder, ("license-apache", "license")) or apache
        elif offered in ("Unicode-3.0", "Zlib"):
            chosen, text = offered, license_text(folder, ("license",))
        elif offered == "MPL-2.0":
            # Used unmodified; its source is the published crate named here.
            chosen = offered
            text = (license_text(folder, ("license",)) or "") + (
                f"\nSource: https://crates.io/crates/{p['name']}/{p['version']}")
        else:
            raise RuntimeError(f"Check license for {p['name']}: {offered}")
        if not text:
            raise RuntimeError(f"Missing license text for {p['name']}")
        sections.extend([f"{p['name']} {p['version']} | {chosen}", text])
        if chosen == "MIT" and "Unicode-3.0" in offered:
            sections.append((folder / "LICENSE-UNICODE").read_text("utf-8").strip())
    # Preserve the toolchain's bundled standard library notices as plain text.
    sections.append(output("rustc", "--version"))
    sections.append((docs / "licenses/MIT.txt").read_text("utf-8").replace(
        "<year> <copyright holders>", "The Rust Project Developers"))
    sections.append((docs / "licenses/Unicode-3.0.txt").read_text("utf-8"))
    data = []
    parser = HTMLParser()
    parser.handle_data = data.append
    parser.feed((docs / "COPYRIGHT-library.html").read_text("utf-8"))
    parser.close()
    sections.append("".join(data))
    return windows_text("\n\n".join(sections))


def bundle(folder, binary, version, model):
    """Lay out the .app by hand: one executable, one icon, one Info.plist."""
    app = folder / APP
    if app.exists():
        shutil.rmtree(app)
    (app / "Contents/MacOS").mkdir(parents=True)
    (app / "Contents/Resources").mkdir()
    exe = app / "Contents/MacOS/moco-converter"
    exe.write_bytes(binary)
    exe.chmod(0o755)
    shutil.copy(ROOT / "build/app.icns", app / "Contents/Resources/app.icns")
    kinds = [("MoCo 运镜文件", ["emily", "ump"]), ("相机工程", ["blend", "aep"])]
    info = {
        "CFBundleName": "MoCo 运镜转换器", "CFBundleDisplayName": "MoCo 运镜转换器",
        "CFBundleIdentifier": BUNDLE_ID + (".pro" if model else ""),
        "CFBundleExecutable": "moco-converter", "CFBundleIconFile": "app",
        "CFBundlePackageType": "APPL", "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundleShortVersionString": version, "CFBundleVersion": version,
        "CFBundleDevelopmentRegion": "zh_CN", "CFBundleLocalizations": ["zh_CN"],
        "LSMinimumSystemVersion": MIN_MACOS, "NSHighResolutionCapable": True,
        "LSApplicationCategoryType": "public.app-category.video",
        "CFBundleDocumentTypes": [
            {"CFBundleTypeName": name, "CFBundleTypeRole": "Viewer", "LSHandlerRank": "Alternate",
             "CFBundleTypeExtensions": extensions} for name, extensions in kinds],
    }
    (app / "Contents/Info.plist").write_bytes(plistlib.dumps(info))
    # Ad-hoc only: there is no Developer ID on the build machine, so no notarization.
    subprocess.run(["codesign", "--force", "--sign", "-", "--timestamp=none", str(app)], check=True)
    subprocess.run(["codesign", "--verify", "--strict", str(app)], check=True)
    return app


def package(edition, metadata, version, licenses):
    model = edition == "PRO"
    flags = [f"--remap-path-prefix={Path.home()}=/user", f"--remap-path-prefix={ROOT}=/src"]
    if not MAC:
        flags.insert(0, "-Ctarget-feature=+crt-static")
    command = ["cargo", "build", *CARGO, "--release", "--target", TARGET]
    if model:
        command.extend(["--features", "model"])
    subprocess.run(command, cwd=ROOT, check=True,
                   env={**os.environ, "CARGO_ENCODED_RUSTFLAGS": "\x1f".join(flags),
                        "MACOSX_DEPLOYMENT_TARGET": MIN_MACOS})
    built = "release/moco-converter" + ("" if MAC else ".exe")
    binary = (Path(metadata["target_directory"]) / TARGET / built).read_bytes()
    mesh = ROOT / "build/pro.blend"
    if model and mesh.read_bytes() not in binary:
        raise RuntimeError("Missing PRO meshes")
    # The shared window adds the web view bindings; a model would add far more.
    if not model and (len(binary) > 9_000_000 or (mesh.exists() and mesh.read_bytes() in binary)):
        raise RuntimeError("Unexpected camera-only binary contents")
    stem = f"MoCo-Converter-{edition}-{SYSTEM}"
    exe = APP if MAC else stem + ".exe"
    guide = (ROOT / "converter/quickstart.txt").read_text("utf-8")
    description = (
        "本版内嵌 PRO 原厂静态网格。选择“Blender 工程”并勾选机械臂，\n"
        "可查看六轴、地轨、相机与青色轨迹线。取消预演可只导出摄像机。\n"
        "地轨和相机外壳为示意模型。转发本版或含网格的工程前，请确认原厂模型\n"
        "再分发许可。只需要相机时，可分发不含模型的纯摄像机版。"
        if model else
        "本版支持摄像机动画和反向预检，不含原厂模型。"
    )
    # Blocks between @@@ lines alternate: shared, macOS only, Windows only.
    parts = guide.split("@@@\n")
    guide = "".join(part for i, part in enumerate(parts) if i % 3 in (0, 1 if MAC else 2))
    guide = (guide.replace("@VERSION@", version).replace("@EXE@", exe).replace("@SYSTEM@", SYSTEM)
             .replace("@EDITION@", "PRO 预演版" if model else "纯摄像机版")
             .replace("@DESCRIPTION@", description))
    files = {"使用说明.txt": windows_text(guide), "ThirdPartyNotices.txt": licenses,
             "LICENSE.txt": (ROOT / "LICENSE").read_bytes(),
             "反向编辑.txt": windows_text((ROOT / "docs/reverse.md").read_text("utf-8")),
             "profile.template.json": (ROOT / "converter/profile.template.json").read_bytes()}
    if not MAC:
        files[exe] = binary
    for value in [binary, *files.values()]:
        for word in [str(Path.home()), str(ROOT), "xwechat_files", "MotionControl.dll"]:
            if any(word.encode(enc) in value for enc in ("utf-8", "utf-16le")):
                raise RuntimeError("Unexpected local or vendor reference")
    folder = DIST / stem
    folder.mkdir(parents=True, exist_ok=True)
    archive = DIST / (stem + ".zip")
    for name, content in files.items():
        (folder / name).write_bytes(content)
    if MAC:
        app = bundle(folder, binary, version, model)
        if set(p.name for p in folder.iterdir()) != set(files) | {APP}:
            raise RuntimeError(f"Unexpected files in {folder}")
        archive.unlink(missing_ok=True)
        # ditto keeps the signature, the executable bit and the Chinese bundle name.
        subprocess.run(["ditto", "-c", "-k", "--norsrc", "--keepParent", str(folder), str(archive)],
                       check=True)
        # Unpack it the way Finder would and check the copy is intact and still signed.
        with tempfile.TemporaryDirectory() as check:
            subprocess.run(["ditto", "-x", "-k", str(archive), check], check=True)
            copy = Path(check) / stem / APP
            subprocess.run(["codesign", "--verify", "--strict", str(copy)], check=True)
            inner = "Contents/MacOS/moco-converter"
            if (copy / inner).read_bytes() != (app / inner).read_bytes():
                raise RuntimeError(f"Invalid package: {archive}")
        listed = [archive, app / "Contents/MacOS/moco-converter"]
    else:
        with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as z:
            for name, content in files.items():
                z.writestr(name, content)
        with zipfile.ZipFile(archive) as z:
            if z.testzip() or set(z.namelist()) != set(files) or z.read(exe) != binary:
                raise RuntimeError(f"Invalid package: {archive}")
        listed = [archive, folder / exe]
    for path in listed:
        print(path.name, path.stat().st_size)
        yield f"{hashlib.sha256(path.read_bytes()).hexdigest()}  {path.relative_to(DIST).as_posix()}"


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--camera-only", action="store_true", help="Build without any model assets")
    args = parser.parse_args()
    icon = "tools/macos_icon.py" if MAC else "tools/windows_icon.py"
    subprocess.run([sys.executable, icon], cwd=ROOT, check=True)
    metadata = json.loads(output("cargo", "metadata", *CARGO, "--format-version", "1",
                                 "--filter-platform", TARGET))
    version = next(p["version"] for p in metadata["packages"] if p["name"] == "moco-converter")
    # Only what this platform links or builds with, not every entry of the lock file.
    used = {node["id"] for node in metadata["resolve"]["nodes"]}
    docs = Path(output("rustc", "--print", "sysroot")) / "share/doc/rust"
    licenses = notices([p for p in metadata["packages"] if p["id"] in used], docs)
    editions = ["Camera"] if args.camera_only else ["PRO", "Camera"]
    hashes = [line for edition in editions for line in package(edition, metadata, version, licenses)]
    filename = "MoCo-Converter-Camera-SHA256.txt" if args.camera_only else "MoCo-Converter-SHA256.txt"
    if MAC:
        filename = filename.replace("-SHA256", f"-{SYSTEM}-SHA256")
    (DIST / filename).write_text("\n".join(hashes) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
