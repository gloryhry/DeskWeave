# DeskWeave 构建、截图与发布

DeskWeave 面向 Windows 10／11 x64，使用 Rust、MSVC ABI 和 Win32 原生图形。无需 Electron、Node.js 或 WebView2 运行环境。发布程序嵌入图标和 PerMonitorV2 清单，SQLite 与 Visual C++ 运行库静态链接。

## 标准开发环境

1. 安装 Rust 稳定版，选择 `x86_64-pc-windows-msvc` 工具链，并安装 `rustfmt`、`clippy`。本次本地验证使用 Rust 1.100.1；其他版本以完整检查结果为准。
2. 安装 Visual Studio Build Tools 的“使用 C++ 的桌面开发”工作负载，包含 x64 MSVC、C++ 库及 Windows 10／11 SDK。
3. 在 **Developer PowerShell** 中进入源码目录，确认 `cargo --version`、`cl.exe` 和 `rc.exe` 可用。Windows SDK 的 `rc.exe` 用于编译图标资源。
4. 首次下载依赖需要网络，依赖版本由 `Cargo.lock` 锁定。

```powershell
rustup component add rustfmt clippy
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\test.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\build.ps1
```

测试脚本依次执行格式检查、全工作区测试和严格 Clippy。`build.ps1` 默认构建 Release，`-Debug` 构建 Debug。脚本只调整当前进程环境；为避免无交互终端中的压缩进度条错误，打包期间临时关闭全局进度显示，并在结束时恢复。

依赖已经缓存时，可以设置 `$env:CARGO_NET_OFFLINE = 'true'` 进行离线检查与构建。

## 发布产物

| 路径 | 内容 |
| --- | --- |
| `dist\DeskWeave-win-x64\DeskWeave.exe` | 可直接运行的程序 |
| `dist\DeskWeave-win-x64.zip` | 程序、README、许可证、第三方声明、文档与截图 |
| `dist\DeskWeave-source.zip` | 源码、锁文件、脚本、工作流和文档；排除工具链、构建输出、Git 数据与测试 profile |
| `dist\SHA256SUMS.txt` | EXE 与两个 ZIP 的 SHA-256 |

示例：

```powershell
.\dist\DeskWeave-win-x64\DeskWeave.exe --preview --no-autostart --profile .\target\preview-profile
```

## 可选验证

```powershell
# 需要交互 Windows 桌面及 GPU／WARP；不会隐藏桌面图标
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\test.ps1 -NativeGraphics

# 请求节假日镜像与 Bing，使用独立测试缓存
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\test.ps1 -LiveSync

# 初始化、打开设置并约 8 秒后正常退出
.\dist\DeskWeave-win-x64\DeskWeave.exe --smoke-test --no-autostart --profile .\target\smoke-profile
```

真实桌面接管、恢复守护、系统开机自启和多显示器应按 [验证报告](VALIDATION_REPORT.md) 记录实机结果，预览截图和单元测试不能代替这些验收。

## 重建 README 截图

需要可交互的 Windows 桌面、Python 3 和 Pillow，先完成 Release 构建。截图脚本不属于常规 CI 构建步骤。

```powershell
python -m pip install Pillow
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\capture_screenshots.ps1
```

脚本依次展示六个预览场景，临时窗口会置顶。它在独立临时目录创建虚构文档、项目目录、待办、笔记、排班和生成壁纸，通过 `--preview --offline --no-autostart --profile ...` 运行真实程序，完成后清理临时数据。输出到 [screenshots](screenshots/)：

| 图片 | 场景 |
| --- | --- |
| `01-desktop-light.png` | 浅色桌面与月历 |
| `02-memo-countdown.png` | 固定备忘、随记和展开的倒计时 |
| `03-calendar-year.png` | 全年日历 |
| `04-desktop-dark.png` | 深色桌面和倒计时 |
| `05-settings-partitions.png` | 分区管理列表与虚构映射路径 |
| `06-settings-calendar.png` | 日历开关和排班模式 |

桌面图仅截主屏工作区，排除任务栏；设置图仅截窗口并裁去 DWM 边缘像素。脚本校验尺寸、文件大小、非黑屏覆盖率和六张图片的差异。提交前仍应检查最终画面与图注。

开发演示参数仅在预览模式生效：

| 参数 | 用途 |
| --- | --- |
| `--demo-desktop <目录>` | 用该演示目录替换真实桌面枚举和对应目录监听 |
| `--demo-path-alias <实际路径>=<展示路径>` | 设置中显示虚构路径，可重复指定，不改变文件引用 |
| `--demo-scene <名称>` | `desktop`、`memo`、`year`、`dark`、`settings-partitions`、`settings-calendar` |
| `--demo-date YYYY-MM-DD` | 备忘场景日期 |
| `--demo-duration-ms <毫秒>` | 通过正常退出流程定时关闭预览 |

演示参数是文档维护工具。仅切换场景不会自动创建虚构 profile，建议使用截图脚本成套生成。

## GitHub Actions CI

[ci.yml](../.github/workflows/ci.yml) 在以下事件触发：

- 推送至 `main`；
- 提交或更新 Pull Request；
- 在 Actions 页手动执行。

工作流使用 `windows-latest`，初始化 x64 MSVC／Windows SDK 和 Rust 稳定版，缓存 Cargo 依赖，执行测试及 Release 打包。成功后上传便携 ZIP 与 SHA-256 清单，保留 14 天。

## Tag 自动发布 Release

[release.yml](../.github/workflows/release.yml) 监听 `v*` 标签，例如 `v0.1.0`、`v0.2.0-beta.1`。发布流程获取完整提交历史和标签，执行测试、严格 Clippy、静态 CRT 构建和打包，再生成中文版本介绍并上传四项附件：

- `DeskWeave-win-x64.zip`
- `DeskWeave-source.zip`
- `DeskWeave.exe`
- `SHA256SUMS.txt`

在提交并推送源代码后，为对应提交添加版本标签：

```powershell
git tag v0.1.0
git push origin v0.1.0
```

包含 `-` 的版本标记为预发布。手动重跑时，在 Actions 选择 Release 工作流并指定**已有标签**。工作流使用仓库 `GITHUB_TOKEN` 的 `contents: write` 权限，不需要个人访问令牌。仓库／组织策略需允许该权限与 GitHub Releases。

### 版本介绍的来源

版本介绍由 [generate_release_notes.ps1](../scripts/generate_release_notes.ps1) 生成：

1. 优先读取根目录 `CHANGELOG.md` 中对应版本的 `## [vX.Y.Z]` 或 `## [X.Y.Z]` 段落。
2. 未维护对应段落时，从上一个标签到当前标签提取提交；首个版本使用全部历史。
3. 根据提交标题、前缀和正文的结构化要点，分类为“新增功能”“问题修复”“优化与重构”“文档与工程”“其他变更”。组合提交中的修复要点也会单独归入问题修复。
4. 附加文件校验值及提交／版本对比链接。

建议以 `feat:`、`fix:`、`perf:`、`refactor:`、`docs:`、`ci:` 等提交说明改动，并在正文清楚记录用户可见的功能或修复，避免只写“更新”。自动脚本以提交记录为依据，不会凭空推断未描述的改动。

可以在本地生成预览；标签尚未创建时，预览使用当前 `HEAD`：

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\generate_release_notes.ps1 -Tag v0.1.0 -OutputPath dist\RELEASE_NOTES.md -ChecksumsPath dist\SHA256SUMS.txt -Repository gloryhry/DeskWeave
```

GitHub 原生自动生成 Release Notes 的标签分类另见 [.github/release.yml](../.github/release.yml)。Tag 发布使用上述脚本的实际提交范围，未关联 PR 的直接提交也会纳入。

## 可选的工作区私有工具链

`scripts/env.ps1` 在 `.tools\cargo` 和 `.tools\rustup` 存在时加载对应工具链；私有 SDK／CRT 完整时为当前进程配置其路径。普通源码归档不包含 `.tools`，继续使用标准 Developer PowerShell 环境，不需要复制本机的绝对编译器路径。

本次本地环境使用 Rust 1.100.1、已安装 MSVC 编译器和工作区 SDK／CRT 组合；这不等同于跨 Windows 版本认证。GitHub Actions 则使用托管 runner 提供的标准 MSVC／SDK。
