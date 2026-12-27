# 开发约定（Agent 必读）

> 复制到每个新项目根目录并改名为 `AGENTS.md`，每次会话开始先读本文件，不要只靠对话记忆。
> 新踩的坑、新约定随时追加到本文件。

## 一、硬性要求

- 思考过程必须用简体中文输出，不要用英文推理；回复默认简体中文。
- 代码错误（含逻辑错误）、冗余和垃圾代码，发现了就当场清理，不要等用户指出、也不要留到以后：
  - 错误：逻辑错误、边界/空指针/并发问题、错误处理缺失、资源泄漏、静默失败（吞掉错误）。
  - 冗余/垃圾：死代码、未使用的函数/字段/导入、复制粘贴的重复逻辑、注释掉的旧代码、调试打印、临时文件、过期 TODO/注释。
  - 清理要保持行为不变，清理后必须重新编译通过、测试通过；会影响功能的先问用户。
- 说「完成」前必须真实编译（必要时启动/截图/读日志验证），不能只凭代码推断。
- git 提交 / 推送 / 发布 Release 前必须先问用户；提交前同步 `README.md` 和版本号。
- 版本号改动必须全量同步到所有出现位置（见第四部分），不能只改一处。
- 改功能后同步更新 `README.md`；不要无故新增依赖。
- **新应用/新项目一律建在 E 盘**：`E:\<项目名>`，不要建在 C 盘、桌面、文档或其它目录。
- **临时文件统一放 `E:\WorkBuddy\.workbuddy\scratch\<项目名>\`**：临时脚本、验证产物、截图、缓存、构建日志、项目工作日志（memory）等一律放这里，按项目名分子目录；**不要放各项目目录下的 `.workbuddy`**，也不要放 `%TEMP%`、C 盘或桌面。注意 `E:\WorkBuddy\.workbuddy\` 同时是 WorkBuddy 应用自身数据目录，只使用其中 `scratch\<项目名>\` 子目录，不要触碰其它文件。
- 踩过的坑、验证过的命令、新约定必须写回本文件，避免重复排查。
- 不主动启动本地服务器/预览服务，用户明确要求时才启动。
- 构建长时间无进展（日志不更新且编译进程 CPU 为 0）视为挂起：终止并重启，不要干等。
- **每次编译/构建/测试都把完整输出（stdout+stderr）保存到本地日志**：日志放统一临时区 `E:\WorkBuddy\.workbuddy\scratch\<项目名>\build.log`（遵守上面临时文件规则），用 tee 同步打印+落盘，每次覆盖只保留最近一次。Bash：`(命令) 2>&1 | tee E:/WorkBuddy/.workbuddy/scratch/<项目名>/build.log`；PowerShell：`(命令) 2>&1 | Tee-Object -FilePath E:\WorkBuddy\.workbuddy\scratch\<项目名>\build.log`。编译失败后直接读该日志定位 error 行，不要只盯终端最后几行；这条对所有项目、所有编译命令生效。

## 二、编译环境（已实测，直接复用，不要重新查找）

- Rust/Cargo：`C:\Users\Administrator\.cargo\bin`
- MSVC：`C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Tools\MSVC\14.40.33807`
- Windows SDK：`C:\Program Files (x86)\Windows Kits\10`，版本 `10.0.19041.0`
- Python（带 PIL）：`C:\Users\Administrator\AppData\Local\Programs\Python\Python310\python.exe`

构建命令（每次整段复制执行；离线加 `--offline`，缺 crate 先联网 `cargo fetch` 补齐）：

```powershell
$msvc='C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Tools\MSVC\14.40.33807'
$sdk='C:\Program Files (x86)\Windows Kits\10'; $ver='10.0.19041.0'
$env:PATH="C:\Users\Administrator\.cargo\bin;$msvc\bin\Hostx64\x64;$sdk\bin\$ver\x64;"+$env:PATH
$env:LIB="$msvc\lib\x64;$sdk\Lib\$ver\ucrt\x64;$sdk\Lib\$ver\um\x64;"+$env:LIB
$env:INCLUDE="$msvc\include;$sdk\Include\$ver\ucrt;$sdk\Include\$ver\shared;$sdk\Include\$ver\um;$sdk\Include\$ver\winrt;$sdk\Include\$ver\cppwinrt;"+$env:INCLUDE
Set-Location <项目目录>
cargo test --offline
cargo build --offline --release
```

## 三、工具与验证

- 编译一律用 PowerShell；沙箱 Bash 写文件/编译不可靠。
- `cmd.exe`、`Add-Type` 会被安全策略拦截；含中文文件用 `[IO.File]::ReadAllText(path, [Text.Encoding]::UTF8)` 读，不要用 `Get-Content` 判断编码。
- 内联 `python -c` 含中文/token 会被安全策略拦截：写脚本文件执行，token 走环境变量，用完删除。
- 个人目录（桌面/文档/下载等）只读扫描不删除；删除只操作项目内文件。
- 验证：test 通过 → 构建成功、零警告 → GUI 启动后截图/读日志确认 → `git status` 确认无临时文件。

## 四、版本号同步清单（改版本号时逐项核对）

- [ ] 版本定义：`Cargo.toml` / `package.json` 等
- [ ] 源码内版本常量与界面显示
- [ ] 版本资源：`.rc`（FILEVERSION/PRODUCTVERSION/字符串）、PE VERSIONINFO、安装包脚本
- [ ] `README.md`：下载链接、当前版本、更新记录
- [ ] 发布产物：exe、`SHA256.txt`、`release-body.md`
- [ ] git tag、GitHub Release 标题/正文/资产名
- 发布：构建并核对版本与哈希 → 提交、打 tag、push → 建 Release 上传资产（无 `gh` 时用 git 凭据 token + REST API，脚本写文件执行）→ 远端下载核对 SHA256。

## 五、架构与已知坑（按项目补充）

- 入口：`src/main.rs`（eframe/egui 界面与状态）；`src/junction.rs`（Junction 创建/读取/删除，只用 `RemoveDirectoryW` 删链接，绝不递归目标）；`src/migrate.rs`（同卷移动/跨卷复制迁移）；`src/validate.rs`（路径规格）；`src/risk.rs`（风险名单）；`src/processes.rs`（占用进程检测）。
- 自测：`src/bin/selftest.rs`（不参与发布），构建后运行 `target\x86_64-pc-windows-msvc\release\selftest.exe`，输出 `ALL SELFTESTS PASSED`。
- 已知坑：
  - Junction 重解析点 `SubstituteName`/`PrintName` 必须以 UTF-16 NUL 结尾且长度不含 NUL，`PrintNameOffset` 留出 2 字节间隔；否则 `FSCTL_SET_REPARSE_POINT` 报错误码 4392。
  - 读取/删除 Junction 用 0 访问权限打开并共享 `FILE_SHARE_DELETE`；链接被占用时也不要用 `GENERIC_READ` 打开。
  - 管理页排序：有效链接（绿色，目标存在）始终排在异常项（红色）之前；同色按路径排序。
  - 构建时 MSVC 的 `link.exe` 必须在 PATH 首位并正确设置 `LIB`，否则误用 Git 的 link 或找不到 `opengl32.lib`。
  - Restart Manager 不能把目录作为注册资源：本机 `RmRegisterResources` 传目录虽返回 0，但 `RmGetList` 返回 `ERROR_ACCESS_DENIED=5`；必须注册具体文件路径，且所有返回码（含首次 `RmGetList` 的 `234=ERROR_MORE_DATA`）都要显式检查，绝不能把查询失败当成「无占用」。全量注册大目录（6000+ 文件）极慢，正确做法是先 `CreateFileW(DELETE)` 探测锁定文件，再只把这几个文件交给 Restart Manager 反查进程。`migrate.rs` 清理源失败时也附带锁定文件清单，避免只报 `os error 5`。
- **发布文件命名约定**：本地 `dist\dirlink.exe`、`dist\SHA256.txt`、`dist\release-body.md` 文件名**不加版本号**；只在 GitHub Release 上传资产时使用带版本号的资产名 `dirlink-vX.Y.Z.exe`（`SHA256.txt` 内容里的文件名也写上传后的带版本名）。

## 六、Rust Windows 桌面应用默认技术栈（流光 TV 已验证，直接沿用）

- **UI 框架：eframe 0.31 + egui 0.31**（glow 渲染），`eframe = { version = "0.31", default-features = false, features = ["glow", "default_fonts"] }`，`egui = "0.31"`，Rust edition 2021。
- **Windows API**：`windows-sys 0.101`，按需开启 `Win32_*` features（不要 features = ["all"]）。
- **无控制台黑窗**：入口加 `#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]`。
- **图标 + 版本资源**：`build.rs` 调用 Windows SDK 的 `rc.exe` 把 `resources/*.rc` 编译成 `.res` 交给链接器（图标 + VERSIONINFO）；找不到 `rc.exe` 仅告警不中断。改 `.rc` 后删除旧 `.res` 强制重新生成。
- **依赖最小化**：配置用 `serde` / `serde_json` / `toml`，时间用 `chrono`，图片用 `image`（只开需要的 features）。
- **视频播放（可选）**：外置 mpv 进程 + 命名管道 IPC + `--wid` 子窗口嵌入；IPC 命令必须非阻塞发送；mpv 子窗口是独立 HWND 会盖住 egui 纹理，打开弹窗时要隐藏子窗口、关闭后恢复。
- **持久化数据**：配置/缓存放 `%LOCALAPPDATA%\<AppName>\`，或用项目目录内文件；临时验证截图/脚本放 `E:\WorkBuddy\.workbuddy\scratch\<项目名>\`。
- 发布产物：release exe + `.rc` 内嵌版本信息 + README + GitHub Release 资产（exe、SHA256.txt）。
