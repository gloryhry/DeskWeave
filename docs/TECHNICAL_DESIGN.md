# DeskWeave技术设计

本文描述 UI 重构后的 Rust + Win32 + Direct2D 工程。目标平台为 Windows 10/11 x64；桌面宿主兼容与实机结果见 [验证报告](VALIDATION_REPORT.md)，视觉与交互约定见 [UI 规范](UI_DESIGN_SPEC.md)。

## 1. 模块与消息流

| 模块 | 职责 |
| --- | --- |
| `apps/desktop/src/app/mod.rs` | App 状态、窗口消息、托盘、文件刷新、布局协调和工作线程结果 |
| `app/backdrop.rs` | 壁纸来源、后台解码、共享材质上传、缩略图和历史图片下载 |
| `app/partition.rs` | 分区绘制、滚动/缩放/移动、框选、排序、拖放交互 |
| `app/calendar.rs`、`app/memo.rs` | 月/年历、日期状态、备忘编辑、IME 与动画 |
| `app/settings/` | 四页 Fluent 设置、原生文本控件协调、键盘导航与即时配置 |
| `theme.rs`、`layout.rs`、`widgets.rs`、`native.rs` | 语义颜色、纯几何、绘制控件、Win32 输入/窗口适配 |
| `crates/core` | 配置、SQLite、日历计算、Bing 与节假日同步 |
| `crates/win_host` | Explorer 挂载、系统主题/壁纸、图标接管/恢复、Shell、OLE、托盘 |
| `crates/render` | Direct3D/DXGI、Direct2D、DirectWrite、DirectComposition、WIC |

没有 Electron、WebView2、常驻 Web 服务或异步运行时。网络使用 `ureq 3` 阻塞客户端及 Windows 证书库，耗时任务进入工作线程。主线程持有主 Store 与窗口/图形状态；后台另开 SQLite 连接，经通道和窗口消息返回结果。

绘制是消息驱动。只在失效、交互、文件/网络结果、跨日或系统变化时提交画面。16 ms UI 定时器仅负责进行中的悬停、滚动条淡出与备忘动画；回调先 KillTimer，只有仍活动时重新设置。笔记保存采用独立 300 ms 防抖，跨日采用一次性定时器，恢复守护使用内核进程等待。此设计不等于已完成新版空闲 CPU/内存实测。

## 2. 窗口、布局与 DPI

保留壁纸 BG、日历 CAL、分界 DIV 和每个独立 PART 窗口。备忘 MEMO 为 `WS_POPUP | WS_CLIPCHILDREN` 顶层输入窗口，设置为普通可缩放顶层窗口。桌面非控件区域不创建全屏透明交互覆盖层。

布局纯函数使用 DIP。分区保存工作区内的局部矩形，窗口定位再加工作区原点与 6 DIP 阴影留白。左侧比例默认 0.68，范围 0.20–0.85；几何计算为日历保留可用最小宽度，并分别约束左右区域。分界拖动实时 reposition，释放后统一持久化；分区缩窄时自动限制其位置和尺寸。

默认布局依据 220 DIP 列宽选择通高等宽列或纵向等高堆叠，多分区使用二维容量。新建分区调用空位查找。首轮布局通过 `layout_v2_initialized` app_state 标记，保留已有用户矩形；显式重置恢复 68% 比例并重新排布。

移动/缩放由交互状态描述，四边/四角有 6 DIP 命中区，移动按 8 DIP 网格及邻边吸附（10 DIP 阈值、16 DIP 间距）。缩放实时重排图标，内容滚动为像素偏移，固定标题栏与内容 viewport 分离，绘制/命中只保留可见单元。

普通调整使用 `DesktopHost::reposition_interactive`、`detach_interactive` 与 SetWindowPos，保留 HWND、OLE 注册及文本草稿；仅宿主重建/显示变化时走完整重建。创建桌面子窗口时沿用 Explorer DPI 上下文，挂载前检查 DPI 兼容。桌面与固定跟随 CAL 的 MEMO 使用主屏 `App.dpi`；可跨屏移动的 SETTINGS 使用 GetDpiForWindow，输入、绘制、EDIT 字体与最小尺寸使用对应比例。混合 DPI 仍需实机检查。

## 3. 图形与主题

`Graphics` 通过共享设备持有低分辨率壁纸材质，长边不超过 640 像素。WIC 在工作线程准备目标图像，主线程创建共享预模糊底图；每张卡片按屏幕原点裁切，并叠加主题染色、细描边和柔和阴影。无法读取壁纸时使用系统桌面背景色回退。系统来源的壁纸显示仍由 Explorer 负责。

`Canvas` 提供圆角裁剪/描边、圆、彩虹取色入口、矢量 Glyph、字重/对齐/换行文本及有界缩略图缓存（最多 20 张）。所有磨砂卡片复用材质，避免每张卡片重复解码大图。应用壁纸仍支持 Fill/Fit/Center、暗化、模糊；WebP 缺系统解码器时使用已有 Rust image 回退。

`ThemeMode::{System,Light,Dark}` 默认 System，通过 AppsUseLightTheme 与 WM_SETTINGCHANGE 更新。语义颜色统一控制桌面、日历、备忘、设置与 EDIT 的背景/文字；全局 `panel_opacity` 范围 0.20–1.0。设置用不透明 Fluent 表面，文本编辑继续使用原生 EDIT，通过 WM_CTLCOLOREDIT 和缓存字体保证中文输入。主题切换与退出均释放替换的 GDI 画刷。

壁纸解码合并进行中的请求，结果附带 generation 和 source；历史下载附带 request，过期结果不覆盖新选择。设备恢复时所有窗体重新加入同一共享 Graphics，重新上传底图和缩略图并保留 EDIT HWND。原生图形冒烟验证资源 API 可用，不证明所有驱动上的视觉质量。

## 4. Explorer 接管与恢复

宿主探测封装在 win_host：发现 Progman/SHELLDLL_DefView，有限超时请求 `0x052C`，按窗口树选择传统 WorkerW 或 Progman 子结构。交互窗与背景窗分别挂入合适层，不按 Windows 版本号硬编码判断。

接管事务按以下顺序运行：

1. 创建、挂载所需窗口，提交首帧并确认宿主可用。
2. 将接管前 FWF_NOICONS、主进程 PID/创建时间和唯一事务持久化到 `desktop-recovery.json`。
3. 启动同一 exe 的恢复守护并完成就绪握手。
4. 隐藏原生图标，确认交互层可用；失败尝试回滚。
5. 正常退出恢复原始标志并清理事务；异常退出由守护尝试恢复，失败保留记录。

隐藏是全局 Shell 标志，因此副屏原图标同样隐藏；仅主屏绘制本应用分区/日历，不修改其他屏幕壁纸。守护核对 PID 和进程创建时间，避免复用；重新挂载继续原事务，不把已隐藏状态当作原始状态。恢复不移动文件，原本隐藏时仍保持隐藏。

守护不是服务，同时终止主程序与守护、会话结束、Shell 故障或记录损坏可能需要下次启动或手动恢复。手动 `--restore-desktop` 默认用 LOCALAPPDATA 下记录，自定义 profile 用 `--recovery-file` 指定。Win+D、虚拟桌面、Explorer 重启及休眠恢复属于实机兼容范围，不能由实现代码推导全部通过。

## 5. 配置、持久化与文件语义

显示名为「DeskWeave」，可执行文件为 `DeskWeave.exe`，默认数据目录为 `%LOCALAPPDATA%\DeskWeave`，数据库为 `deskweave.db`，Run 值和主互斥名均使用 DeskWeave。真实桌面会话还持有旧版兼容互斥量，阻止旧版同时运行。默认新目录尚无数据时会迁移旧版 `%LOCALAPPDATA%\bizhi`，按 sidecar 优先顺序重命名数据库，并幂等修正本地／Bing 缓存路径；中断后可重试，新旧数据库同时存在时拒绝覆盖。`AppConfig` 使用 serde 缺省值兼容旧 TOML，新增三态主题与全局不透明度，保留已有偏好。配置使用临时文件替换与 previous 恢复副本；损坏配置保留原文件并报错。

SQLite 开启 WAL、外键与有限忙等待，使用 schema user_version=3，兼容旧版字段与数据迁移：

| 数据 | 表 |
| --- | --- |
| 分区矩形、引用和排序 | partitions、partition_items |
| 笔记、待办 | calendar_notes、calendar_memos |
| 日期颜色 | calendar_colors |
| 倒计时、批量待办规则、手工休班覆盖 | countdown_events、batch_todo_rules、schedule_overrides |
| 公告元信息和日期安排 | holiday_sources、holidays |
| 迁移/界面/来源状态 | app_state |

`migrate_palette_v2` 按旧八色索引迁移至新色，app_state 标记确保只做一次；自定义色保留。`reorder_items` 在事务内更新稳定排序，保存 Shell parsing name 与显示名，不持久化跨进程 PIDL 指针。月/年历范围查询共用色标、待办、笔记摘要。

虚拟分组分类只改变引用，默认分区显示未分类桌面项目；文件夹映射重新枚举真实目录。Shell 通知经合并后异步刷新，避免每帧扫描。双击使用 Shell 打开，右键使用 IContextMenu 并转发扩展菜单消息，外部拖入 IDropTarget，映射目录由 IFileOperation 处理真实复制/移动。外部窗口遮挡内部卡片时优先外部拖放。

备忘使用独立窗口和原生 EDIT，150 ms 高度动画，300 ms 防抖笔记保存。待办/颜色先写成功再更新本地状态；失败保留草稿、显示错误并阻止失焦收起。IME 组合时延迟关闭/日期切换，确认 Enter 有短时间保护；ChooseColorW 使用 modal_open 防止弹窗失焦销毁。设置 resize/滚动复用 EDIT，不丢未提交文字。

### 备份与恢复

导出在所选目录建立带时间戳文件夹，使用 SQLite 在线备份保存 deskweave.db，并保存 config.toml。导入 standalone 数据库保持原配置；成套备份先解析、校验配置，再替换数据库。恢复前在 profile/backups 保留当前数据与配置，数据库恢复内部先经内存暂存、迁移及完整性验证。

恢复后刷新文件、分区、主题、日历、备忘与壁纸；普通运行按恢复的偏好同步自启，preview/no-autostart 不写注册表。备份不含原文件或壁纸缓存，不能保证跨电脑的路径继续有效。

## 6. Bing、日历与节假日

Bing 使用 HTTPS `HPImageArchive.aspx` 请求最近七天（默认 zh-CN），保存日期/标题/版权/来源，元数据可复用六小时。大图优先 UHD，失败退回服务 URL，单张上限 40 MB，验证后入缓存，清理到最近七张及总量 256 MB。UI 点击后才按需下载，离线保留已有画面。

缩略图独立存放 wallpapers/bing/thumbs，优先 400×240，失败可回退 320×240，单张上限 2 MiB，保留最近 14 张；与大图清理互不干扰。开启设置读取七日缩略图，网络和解码在后台，上传及绘制在主线程。

农历、节气使用 lunar_rust 离线计算，常见节日由内置离线表按公历/农历/节气规则推导（不使用 lunar_rust 的节日表），不将其内置调休表用作法定休/班来源。节假日采用 [NateScarlet/holiday-cn](https://github.com/NateScarlet/holiday-cn) 的国务院公告衍生数据，这是第三方镜像，应用保存 gov.cn 公告链接并校验年份/日期/重复项。

公告年份和安排日期可能不同；当前/次年分别同步，冲突日期采用较新公告年份。整份来源事务替换，失败不删除缓存；404 或空公告标未公布/未收录。优先 jsDelivr，回退同仓库 GitHub raw；ETag 按源 URL 条件请求。常规七天后检查，失败六小时后重试；没有公告不推测假期。

## 7. 构建与验证

构建锁定 Cargo.lock，本轮无新增外部 crate。脚本加载已有本地工具链或标准 Rust MSVC/Windows SDK，Release 产出 exe、便携 zip、源码 zip 和 SHA-256 清单。test.ps1 执行格式、全工作区测试与严格 Clippy；NativeGraphics 增加隐藏窗口的原生绘图测试，LiveSync 为可选真实网络测试。

DeskWeave 更名与迁移验证通过 153 项普通单元／辅助工具测试、严格 Clippy 及 1 项显式原生图形测试；具体测试记录见验证报告。Release 预览冒烟仅证明选定配置的初始化、绘制和正常退出，不替代全部 UI 操作。新版本 Win+D、Explorer 重启、混合 DPI、中文组合输入、真实 Shell 传输及长期资源/性能仍需实机验收；重构前网络、接管和性能采样在报告中单列为历史基线。


## 8. 演示截图与发布流水线

`--demo-*` 参数仅在预览模式解析。演示桌面来源替换初始化、后台与手动刷新中的真实桌面枚举，同时使用演示目录通知；路径别名只影响设置展示，不修改实际引用。场景参数控制月／年视图、固定备忘、倒计时及设置页，演示退出定时器复用正常关闭流程。

`scripts/capture_screenshots.ps1` 生成独立虚构文件、SQLite profile 和原创壁纸，先以预览启动真实应用，再截取工作区或设置窗口；设置图裁除 DWM 外框角落，避免把背景像素带入文档。该脚本依赖 Windows 交互桌面、Python 与 Pillow，不属于常规 CI 任务。

CI 在 Windows MSVC 环境运行格式、测试、Clippy 和 Release 打包。Tag 工作流获取完整历史，生成中文功能／修复说明与校验清单后创建 GitHub Release；源码归档使用显式目录清单，排除工具链、测试 profile、缓存与编译输出。
