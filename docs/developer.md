# 命令行、构建和测试

使用方法见[首页](../README.md)。现场参数见[反向检查](reverse.md)。

## 命令行

Windows 程序是 `.exe` 文件。macOS 程序在应用包内：`MoCo 运镜转换器.app/Contents/MacOS/moco-converter`。两端参数相同。

**转换**

```sh
moco-converter --convert --out ./output --jsx --py --blend 镜头.emily 场景.ump
```

| 参数 | 作用 |
| --- | --- |
| `--jsx` `--py` `--blend` `--aep` | 选择格式，至少选一个。`--aep` 仅 Windows |
| `--out <目录>` | 指定输出目录。省略时存到源文件旁边 |
| `--blender <路径>` `--ae <路径>` | 指定 Blender 或 After Effects 的程序 |

**检查**

```sh
moco-converter --reverse --out ./review --shot 1 --profile site.json 镜头.blend
```

| 参数 | 作用 |
| --- | --- |
| `--shot <序号>` | 选择镜头。工程只有一个镜头时可以省略 |
| `--rail <毫米>` | 指定固定的地轨 E1 |
| `--reference <文件>` | 从帧数相同的 `.emily` 读取地轨 E1 |
| `--profile <文件>` | 指定现场参数 |
| `--emily` | 检查通过并且复核记录匹配时，写出 `.emily` |

失败时，程序返回非零退出码。检查命令成功只表示报告已生成，不表示可以导出。

## 构建

**macOS**：安装 Rust 1.92 或更新，以及 Xcode 命令行工具。

```sh
python3 tools/package_converter.py --camera-only
```

**Windows x64**：安装 Rust MSVC、Windows SDK、Python 3.10 或更新，以及 Pillow。

```powershell
cargo fetch --locked --manifest-path converter/Cargo.toml --target x86_64-pc-windows-msvc
python tools/package_converter.py --camera-only
```

两端都需要 Rust 的 `rust-docs` 组件。安装包在 `dist/` 中。

`model` 功能把机械臂模型放进程序。本仓库不提供模型。没有授权的模型文件时，使用 `--camera-only`。

## 测试

```sh
cargo test --locked --manifest-path motion/Cargo.toml
cargo test --locked --manifest-path converter/Cargo.toml
python3 tools/test_reverse_converter.py /Applications/Blender.app/Contents/MacOS/Blender
```

最后一条命令测试 `dist/` 中的安装包，需要 Blender。测试只使用合成数据。**不要把测试参数用于设备。**

## 目录

- `motion/`：Rust 核心，负责文件解析、运动学和安全检查。
- `converter/`：程序、界面和 Blender / AE 脚本。
- `blender_moco/`：两端共用的 AE 和 Blender 脚本片段，编译时嵌入程序。
- `tools/`：打包、图标和回归测试。
