# DeskWeave

**把文件、日程与壁纸编织在同一个 Windows 桌面上。**

[![CI](https://github.com/gloryhry/DeskWeave/actions/workflows/ci.yml/badge.svg)](https://github.com/gloryhry/DeskWeave/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/gloryhry/DeskWeave)](https://github.com/gloryhry/DeskWeave/releases)
![Windows 10 / 11 x64](https://img.shields.io/badge/Windows-10%20%2F%2011%20x64-0078D4)
![Rust · Win32 · Direct2D](https://img.shields.io/badge/Rust-Win32%20%2B%20Direct2D-DEA584)
[![AGPL-3.0](https://img.shields.io/badge/License-AGPL--3.0-blue)](LICENSE)

DeskWeave 是一款 **Rust 编写的 Windows 原生桌面分区与日历壁纸工具**。左侧用自由布局的卡片整理文件，右侧把月历、全年日历、日期备忘、待办、排班和倒计时放在随时可见的位置；背景可使用系统壁纸、本地图片、Bing 每日图片、在线预设视频或本地导入视频。

界面基于 Win32、Direct2D、DirectWrite 与 DirectComposition，实现浅色／深色磨砂卡片与 Fluent 设置中心。程序没有 Electron 或 WebView2 运行时依赖；SQLite 与 Visual C++ 运行库静态链接，提供 Windows x64 便携包。绘制采用事件驱动与按需刷新，具体性能和桌面兼容情况以实际测试为准。

[下载最新版本](https://github.com/gloryhry/DeskWeave/releases/latest) · [快速开始](#快速开始) · [功能介绍](#功能介绍) · [构建与发布](#构建与发布)

## 界面预览

以下为 **DeskWeave 实际运行的预览截图**，使用独立演示数据、虚构文件名、样例待办与原创生成壁纸。截图中的路径属于虚构的 `Demo` 用户；不包含拍摄电脑的真实桌面文件、用户目录、任务栏或其他应用。演示休／班数据仅用于展示界面。

### 浅色桌面：分区、月历和倒计时

![DeskWeave 浅色桌面：工作文档、桌面、项目资料三个分区和右侧月历](docs/screenshots/01-desktop-light.png)

虚拟分区整理工作文档，文件夹分区展示项目资料；右侧月历同时呈现农历、节气、节日、休／班状态、日期色标及待办／随记标记，倒计时可折叠为标题栏。

### 日期备忘：待办、随记与事件倒计时

![日期备忘卡片与展开的事件倒计时](docs/screenshots/02-memo-countdown.png)

点击日期打开可固定、移动和缩放的备忘卡片，查看待办完成状态、编辑中文随记，并用日期颜色区分安排。独立倒计时面板展示事件与剩余天数。

### 全年视图：十二个月一屏浏览

![全年日历与日期状态标记](docs/screenshots/03-calendar-year.png)

月／年切换保留日期上下文；全年日历按可用宽度调整列数并支持滚动，年视图收起倒计时面板，为日期浏览留出空间。

### 深色桌面：统一的磨砂主题

![DeskWeave 深色磨砂桌面、月历与事件倒计时](docs/screenshots/04-desktop-dark.png)

分区、日历、备忘与设置共用主题配色。磨砂卡片从壁纸采样材质，同时保留清晰的文字、图标与日期状态。

### 分区管理：虚拟分组和目录映射

![分区管理设置：分区类型、显示开关和虚构的目录映射路径](docs/screenshots/05-settings-partitions.png)

设置中心集中管理新建、重命名、删除和显隐。列表区分默认桌面、虚拟分区与文件夹分区；继续向下滚动可以调整布局与外观。

### 日历设置：显示偏好与大小周排班

![日历显示开关与工作休息安排的大小周模式](docs/screenshots/06-settings-calendar.png)

农历、节气、节日和每周起始日均可独立配置。排班支持双休、单休、大小周与按月自定义，页面下方还提供批量待办、节假日同步及色标名称设置。

## 功能介绍

### 文件分区与自由布局

- **虚拟分组**：只保存文件引用，适合按项目或用途组织文件。分类、取消分类或删除分区不会搬动和删除原文件。
- **文件夹映射**：直接展示绑定目录的文件和子文件夹；创建、恢复备份及手动刷新时载入目录内容。
- **自由布局**：拖动标题移动，拖动四边或四角缩放；支持 8 DIP 网格、邻边吸附、双击标题折叠与展开。
- **自动避让**：新建优先寻找空白空间，必要时拆分现有分区；移动、缩放和调整工作区比例时联动调整邻区。取消手势会恢复布局基线。
- **文件操作**：支持选择、Ctrl 多选、框选、双击打开、原生 Shell 右键菜单以及 OLE 拖入／拖出。内容超出分区时按像素滚动，标题栏保持固定。
- **排序与刷新**：默认按系统入口、应用／应用快捷方式、文件夹、普通文件分类，同类按名称排列；手动拖动保留自定义顺序，可恢复默认分类排序。文件变化通知合并后异步刷新。
- **工作区调整**：拖动左右分界，或在设置中调整 20%–85% 比例；锁定布局后仍能选择、打开、滚动和分类文件。

默认“桌面”分区显示未分类桌面文件和此电脑、回收站等 Shell 对象，不能删除或隐藏。自动避让受最小尺寸和工作区容量限制，分区过多时需要扩大工作区或减少可见分区。

> 文件夹分区中的拖入会执行 Windows Shell **真实复制／移动**：默认复制，Shift 请求移动，Ctrl 请求复制，由系统处理冲突与取消。原生右键菜单里的删除、重命名也会实际修改文件。

### 日历、节日与灵活排班

- 月历与全年视图切换；点击年月标题进入年视图，点击年历月份返回对应月份，支持前后导航与“今天”。
- 1901–2100 年离线农历与二十四节气，内置常见公历／农历节日。月历副标签按“节日 → 节气 → 农历”优先显示，节日可独立关闭。
- 从 [holiday-cn](https://github.com/NateScarlet/holiday-cn) 同步国务院公告衍生的放假／调休数据，并保留公告来源；网络不可用时继续使用缓存，未公布的安排不会推测生成。
- 排班支持双休、单休、跨年连续的大小周，以及按月自定义；日期右键可快速设置休／班或恢复默认。
- 休班判定优先级为 **手动指定 → 官方节假日／调休 → 周排班规则**。
- 月／年历共用状态标记：未完成待办显示蓝点，全部完成变为绿点，随记显示独立琥珀点；日期颜色与状态点分别表达信息。

### 日期备忘、批量待办和倒计时

- **日期备忘**：点击日期展开，支持拖动、四边／四角缩放、尺寸记忆、图钉固定、Esc 与失焦收起；空间不足时自动调整弹出位置。
- **多行待办**：输入框和条目按文本自动增高，支持行内编辑、勾选、删除。Enter 提交，Shift+Enter 换行，并保留中文输入法组合保护。
- **自由随记**：可折叠的中文多行编辑区，300 ms 防抖保存；切换日期、失焦、折叠和退出前刷新内容。纯空白内容按清空处理。
- **日期色标**：八个预设颜色、可编辑的语义名称与系统自定义取色器。
- **批量待办**：按多个日期、每周指定星期或每月指定日期生成；支持起止范围、同日同内容去重和短月跳过无效日期，单条规则最多生成 730 个日期。编辑／删除规则时保留已完成历史。
- **倒计时面板**：新增、编辑和删除事件，展示“还有 X 天”“今天”“已过去 X 天”；当天与未来事件优先，过去事件后置并弱化显示。

### 壁纸与统一主题

- 支持系统原壁纸、本地 JPG／PNG／BMP／WebP 与 Bing 最近七日图片；「壁纸来源」内可切换静态壁纸与动态视频视图。
- 动态视频库内置 156 条 Apple Aerials 视频及分类预览，按需下载，提供进度与取消；支持导入本地 MP4／MOV／MKV／WebM／M4V／AVI，复制到应用视频缓存，原文件移动后仍可播放。
- 视频静音循环，优先 D3D11VA 硬件解码，不可用时自动使用 CPU 兼容解码。支持手动暂停／继续、遮挡桌面自动暂停与锁屏暂停；视频缓存支持单条删除及清理未使用项，不自动淘汰。
- 支持 Fill／Fit／Center、暗化和模糊；视频画面实时更新，前景磨砂卡片约每 125 ms 在 GPU 端同步底图。Bing 缩略图与大图分别缓存，选中后按需下载。
- 正式构建内嵌 FFmpeg 8.1 LGPL 解码组件，首次使用视频时解压至数据目录；未内嵌的构建可在动态视频页下载组件。视频格式能否流畅播放仍取决于片源、显卡及系统资源。
- 跟随系统、浅色和深色三种主题，卡片不透明度 20%–100%。桌面与备忘共享壁纸磨砂材质，设置中心使用不透明 Fluent 表面和原生文本控件。
- 四页设置中心支持 Tab、方向键、Space／Enter 和 Esc，开关和滑块即时反馈。

### 安全接管与本地数据

普通模式将界面嵌入 Explorer 桌面，接管前持久化原图标状态并启动恢复守护。正常退出恢复原状态，主进程异常退出后由守护或下一次启动处理恢复记录。程序主要在主屏显示界面，副屏保留原壁纸；原生图标显隐属于 Shell 全局状态，因此副屏原图标也会隐藏。

分区布局、引用、备忘和排班保存在本地 SQLite，偏好保存在 TOML。设置中心支持在线备份与恢复，恢复前自动保存当前数据。详细兼容边界见 [验证报告](docs/VALIDATION_REPORT.md)。

## 快速开始

1. 打开 [Releases](https://github.com/gloryhry/DeskWeave/releases/latest)，下载 `DeskWeave-win-x64.zip`。
2. 解压到固定位置，运行 `DeskWeave.exe`。支持 Windows 10／11 x64，无需安装额外 Web 运行时。
3. 首次普通运行打开设置中心；按需创建分区、调整主题、壁纸和排班。首次默认启用当前用户开机自启，可在“常规与备份”中关闭。
4. 使用托盘菜单打开设置、刷新文件；退出时选择 **“恢复系统图标并退出”**。

更换 EXE 目录后，普通运行会更新已启用的自启路径。关闭自启的偏好会持续保留。

### 预览与命令行

```powershell
# 独立预览，不接管系统图标、不修改启动项、不自动联网
.\DeskWeave.exe --preview --no-autostart --profile .\preview-profile

# 初始化、绘制与正常退出的约 8 秒冒烟检查
.\DeskWeave.exe --smoke-test --no-autostart --profile .\smoke-profile
```

| 参数 | 作用 |
| --- | --- |
| `--preview` | 独立窗口预览，不接管图标、不写自启、不自动联网；仍会读写所选 profile。 |
| `--smoke-test` | 预览模式，打开设置并在约 8 秒后退出。 |
| `--offline` | 禁止同步网络请求，使用已有本地缓存。 |
| `--no-autostart` | 跳过系统启动项写入；普通模式仍会接管桌面。 |
| `--profile <目录>` | 指定配置、数据库、日志和壁纸缓存目录。 |
| `--diagnose` | 在数据目录生成诊断后退出；宿主探测可能请求 Explorer 创建桌面层。 |
| `--restore-desktop` | 按恢复记录还原图标原始状态，不覆盖活动接管会话。 |
| `--recovery-file <文件>` | 为恢复命令指定自定义 profile 的恢复记录。 |
| `--host-smoke-test` | 真实接管桌面并在约 8 秒后退出；不写自启、不自动联网。 |

### 退出与桌面恢复

优先通过托盘正常退出。需要手动处理遗留恢复记录时：

```powershell
.\DeskWeave.exe --restore-desktop
# 自定义 profile 的恢复记录（示例目录）
.\DeskWeave.exe --restore-desktop --recovery-file "C:\DeskWeaveData\desktop-recovery.json"
```

恢复不搬动文件，也不重排原生图标；原本隐藏图标时仍恢复为隐藏。若同时结束主程序与守护、Explorer 持续不可用或恢复记录损坏，可能需要后续启动或手动恢复，应保留恢复记录。

## 数据、备份与旧版迁移

默认数据目录：`%LOCALAPPDATA%\DeskWeave`。

| 内容 | 位置 |
| --- | --- |
| 布局比例、主题、自启、日历与壁纸偏好 | `config.toml` |
| 分区引用、排序、备忘、待办、倒计时、排班与节假日缓存 | `deskweave.db`（运行时可能有 `-wal`／`-shm`） |
| 本地壁纸与 Bing 缓存 | `wallpapers\local`、`wallpapers\bing`、`wallpapers\bing\thumbs` |
| 动态预设、本地视频副本与预览图 | `wallpapers\videos\presets`、`wallpapers\videos\local`、`wallpapers\videos\thumbs` |
| 视频解码组件（首次使用时解压） | `runtime\ffmpeg-8.1-lgpl` |
| 日志和诊断 | `deskweave.log`、`diagnostics.txt` |
| 桌面恢复事务 | `desktop-recovery.json` |
| 导入前的自动备份 | `backups\` |

在 **设置 → 常规与备份 → 导出备份** 中选择目录，程序生成带时间戳的备份文件夹，包含 SQLite 在线备份和配置。导入时选择数据库并确认；成套备份同时恢复配置，单独数据库备份也可导入，当前数据会先保存到 `backups`。

备份包含已提交的 WAL 数据，**不包含用户原文件、图片／视频壁纸缓存与解码组件**。跨电脑迁移时还需复制所需视频缓存和原文件；运行期间直接复制单独 `.db` 文件不能代替在线备份。

### 从旧版升级

先从托盘退出旧版，再运行 DeskWeave。默认数据目录尚无新数据时，程序将 `%LOCALAPPDATA%\bizhi` 自动迁移至 `%LOCALAPPDATA%\DeskWeave`，重命名旧数据库及其 WAL／SHM 文件，修正缓存壁纸路径。已有 DeskWeave 数据会保留，发现新旧数据库冲突时会停止并提示确认，不会覆盖。

使用 `--profile` 的旧目录支持原地数据库改名；旧版 `bizhi.db` 备份仍可导入。普通运行更新自启时会清理旧版启动项。迁移步骤支持中断后重试，旧版仍在运行时会提示先退出。

## 构建与发布

需要 Windows x64、Rust MSVC、Visual Studio C++ 构建工具及 Windows SDK。依赖由 [Cargo.lock](Cargo.lock) 锁定，首次构建需下载依赖。在 Developer PowerShell 中运行：

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\test.ps1
# 可选：原生 Direct2D 图形测试，需要交互桌面及 GPU／WARP
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\test.ps1 -NativeGraphics
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\build.ps1
```

产物位于 `dist\`：`DeskWeave-win-x64\DeskWeave.exe`、`DeskWeave-win-x64.zip`、`DeskWeave-source.zip` 和 `SHA256SUMS.txt`。调试版本可使用 `build.ps1 -Debug`。详细环境、截图重建和可选验证见 [构建说明](docs/BUILD.md)。

### GitHub Actions

- **CI**：推送到 `main`、提交 Pull Request 或手动触发后，自动执行格式检查、工作区测试、严格 Clippy 和 Windows x64 Release 构建，并上传便携包与校验清单。
- **Release**：推送 `v*` 标签自动测试、构建并发布 GitHub Release，附带 EXE、便携 ZIP、源码 ZIP 和 SHA-256 清单。包含 `-` 的标签（如 `v0.2.0-beta.1`）标记为预发布。
- **版本介绍**：优先使用 `CHANGELOG.md` 中对应版本的内容，否则从上一个标签以来的提交标题和正文提取新增功能、问题修复、优化及工程变更；首个版本使用全部提交历史，并附校验值和变更链接。建议提交使用 `feat:`、`fix:`、`perf:`、`docs:` 等前缀。

将代码提交并推送后，例如发布当前 `0.1.0` 版本：

```powershell
git tag v0.1.0
git push origin v0.1.0
```

仓库需允许工作流使用 `GITHUB_TOKEN` 写入 Releases。还可在 Actions 中手动选择已有标签重新执行发布。发布流程及维护方式见 [构建说明](docs/BUILD.md)。

## 工程结构与文档

```text
apps/desktop/       Win32 应用、桌面分区、日历、备忘、倒计时与设置
crates/core/        配置、SQLite、农历/节日、排班、批量待办与同步
crates/win_host/    Explorer 宿主、恢复守护、Shell、OLE 和托盘
crates/render/      Direct2D / DirectWrite / DirectComposition / WIC
scripts/           构建、测试、截图和版本介绍生成
.github/           CI、Tag 自动发布和 Release 分类配置
docs/screenshots/  脱敏演示数据的真实运行截图
ui/                历史视觉设计参考与架构示意图
```

- [构建与发布说明](docs/BUILD.md)
- [技术设计](docs/TECHNICAL_DESIGN.md)
- [UI 与交互规范](docs/UI_DESIGN_SPEC.md)
- [验证报告与实机验收边界](docs/VALIDATION_REPORT.md)
- [架构参考图](ui/architecture.svg)

## 许可证

本项目采用 [GNU Affero General Public License v3.0 (AGPL-3.0)](LICENSE)。发布包附带 `THIRD_PARTY_NOTICES.txt`，列出静态链接依赖的许可声明。
