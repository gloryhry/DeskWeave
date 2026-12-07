# Windows x64 构建

源码使用 Rust 2024 edition 和 MSVC ABI，仅构建 Windows x64；没有 Electron、Node.js 或 WebView2 运行依赖。发布程序嵌入图标及 PerMonitorV2 清单，SQLite 和 Visual C++ 运行库静态链接。

## 标准开发机

1. 安装稳定版 Rust，选择 `x86_64-pc-windows-msvc` 工具链，并安装 `rustfmt`、`clippy` 组件。最终交付工作区使用 Rust 1.100.1；其他版本以完整检查结果为准。
2. 安装 Visual Studio Build Tools 的“使用 C++ 的桌面开发”工作负载，包含 x64 MSVC 编译工具、C++ 库及 Windows 10/11 SDK。
3. 打开该 Visual Studio 提供的 **Developer PowerShell**，进入解压后的源码目录。确认 `cargo --version`、`cl.exe`、`rc.exe` 可用。SDK 的 `rc.exe` 用于编译应用图标资源。
4. 首次下载 crates.io 依赖需要网络；依赖版本由 `Cargo.lock` 锁定。

```powershell
rustup component add rustfmt clippy
powershell -ExecutionPolicy Bypass -File .\scripts\test.ps1
powershell -ExecutionPolicy Bypass -File .\scripts\build.ps1
```

`build.ps1` 默认构建 Release；`-Debug` 构建 Debug。脚本只改变自身进程的环境，不设置系统 PATH，也不安装工具。

输出：

- `dist\bizhi-win-x64\bizhi.exe`：可直接运行的程序。
- `dist\bizhi-win-x64.zip`：程序、许可证、第三方声明、设计文档和验证报告。
- `dist\bizhi-source.zip`：完整项目源码及锁文件，不包含工具链、编译输出和测试 profile。
- `dist\SHA256SUMS.txt`：上述程序和两个 ZIP 的 SHA-256。

## 本工作区的可选私有工具链

本机原有 Visual Studio 安装不完整。交付验证时额外准备了工作区 `.tools` 下的 Rust、Windows SDK 及 CRT 文件，配合已安装的 MSVC 编译器构建；这套组合不等同于完整的标准 Visual Studio 安装，也不打入源码包。

`scripts\env.ps1` 在私有 Cargo 存在时才设置私有 `CARGO_HOME`，在私有 Rustup 存在时才设置 `RUSTUP_HOME`。它通过 `vswhere` 和安装目录探测可用的 MSVC 版本，优先使用 Hostx64，缺少时允许 Hostx86 编译 x64 目标；私有 SDK/CRT 完整时为当前进程配置其路径。当前验证组合为已安装 MSVC 14.50、私有 CRT 14.44、SDK 10.0.26100.0。

普通源码包没有 `.tools`，继续使用 Developer PowerShell 的标准安装环境。不要复制本机的绝对编译器路径到其他电脑。

## 可选验证

```powershell
# 需要可交互 Windows 桌面及 GPU 或 WARP；不会隐藏桌面图标。
powershell -ExecutionPolicy Bypass -File .\scripts\test.ps1 -NativeGraphics

# 请求节假日镜像与 Bing，并写入独立 target/live-sync-check 缓存。
powershell -ExecutionPolicy Bypass -File .\scripts\test.ps1 -LiveSync

# 不接管桌面、不修改启动项的应用预览；仍可写入这个测试 profile。
.\dist\bizhi-win-x64\bizhi.exe --preview --profile .\target\preview-profile
```

真实桌面接管、守护恢复、开机登录及多显示器测试应按 [验证报告](VALIDATION_REPORT.md) 记录实际结果；仅编译或通过单元测试不代表这些交互场景已验收。
