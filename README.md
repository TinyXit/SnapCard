# SnapCard

一款用 **Rust + Tauri 2 + 原生 HTML / CSS / JavaScript** 开发的 Windows 桌面截图与贴图工具。按热键框选或单击窗口，在冻结画面上标注、打码、取色；成图可复制、保存、置顶，也可在本机离线 OCR。

SnapCard 是自由软件，使用 **GNU General Public License v3.0（GPL-3.0-only）**。

- Gitee：<https://gitee.com/ctsq/SnapCard>
- GitHub：<https://github.com/TinyAII/SnapCard>
- 安装包下载：Gitee 发行版 <https://gitee.com/ctsq/SnapCard/releases> / GitHub Releases <https://github.com/TinyAII/SnapCard/releases>
- 问题反馈：请在对应平台的 Issues 中说明系统版本、SnapCard 版本、复现步骤和相关日志（日志可能包含本机路径，请先自行检查）。

## 当前版本：v0.9.6

安装版通过 NSIS 安装到当前用户目录，可选择安装路径。解压后的程序只需要与同目录的 `DirectML.dll` 配套；完整 GPL 许可证随安装目录分发。

### 截图与编辑

- 全局截图热键默认 `F1`，可绑定其他组合键；支持延迟截图与重截上次区域。
- 拖拽框选或单击高亮窗口；支持滚动长截图。
- 矩形、椭圆、箭头、直线、画笔、荧光笔、文字、序号、马赛克、模糊、橡皮擦；撤销、重做。
- 像素放大镜与取色，支持 RGB / HEX / HSL。
- 导出 PNG / JPEG / WebP；可选美化留白、圆角、阴影、渐变背景等。

### 复制、保存与历史

- `Enter` 复制最终成图并完成；`Ctrl+S` 保存。
- 保存成功后默认把**实际写盘的最终成图**同时复制到系统剪贴板。
- 可选择自动静默保存、原生另存为对话框或独立保存工作台。
- 可见成图默认保存到系统「图片」目录（`%USERPROFILE%\Pictures`，例如 `C:\Users\XIAOJIE\Pictures`），在资源管理器左侧「图片」直接可见，不随安装盘改变；仍可自选其他目录。隐藏的内部历史与原图仍使用安装盘目录（本机为 `E:\截图\SnapCard历史`），与对外成图分开。
- 本机截图历史可设置保留数量，支持查看、复制、删除与清空；只管理索引登记的自有文件。

### 离线 OCR、翻译与贴图

- OCR 使用随程序内嵌的 PP-OCRv6 small 模型和 ONNX Runtime，识别在本机完成，不需要上传截图。
- OCR 结果可编辑、复制；可选分段翻译，使用 MyMemory 公共接口，只有使用翻译时才联网。
- 截图或历史记录可置顶为独立窗口，支持复制与保存。

### 签名自动更新

- 内置 BumpAPI 版本检查，公开 `app_key` 为 `app_b243bd1218e3c8f8361bb5f4`；管理端 API 密钥不进入客户端与仓库。
- 启动约 6 秒后后台检查一次；断网、离线或服务异常只记日志，不弹窗、不阻塞截图。
- 「设置 → 关于 → 软件更新」可手动检查；发现新版会显示版本、说明、发布时间与摘要。
- 对更新清单强制验证 ECDSA P-256 签名（`ecdsa-p256-sha256-v1`）；不匹配或响应不完整时拒绝。
- 下载后核对完整安装包的 SHA-256 才允许安装；由用户点击「安装更新并重启」后，才退出并静默调用当前安装目录上的 NSIS 安装器。
- 下载来源可由已签名的更新清单选择 Gitee / GitHub Releases 等 HTTPS 地址，安装包不提交进 Git 历史。

## 隐私与网络

- 截图、标注、取色、历史、本地 OCR 默认在本机完成；程序不嵌入统计 SDK。
- 启动时仅向 `https://bump.tinyaii.cn/api/v1/check` 查询一次版本，携带公开应用标识、当前版本、平台与通道；不会上传截图、历史或设置。
- 只有主动点击检查更新、下载更新或安装更新时才进行对应网络/文件操作；更新安装始终需要确认。
- 只有主动使用翻译时才将待翻译文字发送到配置的翻译服务；翻译服务、BumpAPI 及其托管平台仍受各自隐私规则约束。
- 截图历史、剪贴板与保存文件保留在本机指定目录；自动更新下载的临时安装器在 `%APPDATA%\SnapCard\updates`，不放入成图目录。

## 从源码构建

环境：Windows 10/11 x64、Rust 稳定工具链、Tauri CLI 2、WebView2 Runtime；前端是原生 HTML/CSS/JS，无 Node 构建步骤。

```powershell
cd snapcard
cargo tauri build --bundles nsis
```

- 可执行文件：`src-tauri/target/release/snapcard.exe`
- 安装器：`src-tauri/target/release/bundle/nsis/SnapCard_0.9.6_x64-setup.exe`
- 运行测试：`cargo test --manifest-path src-tauri/Cargo.toml --lib`
- `src-tauri/models/` 是离线 OCR 模型与字典；`src-tauri/DirectML.dll` 是 ONNX Runtime 的 DirectML 后端运行库，构建后需与 exe 同目录。
- 安装后的程序使用 `--settings` 打开设置、`--capture` 作为截图冒烟入口、`--autostart` 静默驻留托盘。运行日志在 `%APPDATA%\SnapCard\snapcard.log`。

## 仓库结构

```text
snapcard/
├── LICENSE                     GPL-3.0 完整许可证
├── README.md
├── dist/                       本地构建的安装器与 .sha256（不提交安装包，正式文件放 Releases）
├── src/                        原生前端页面、样式和脚本
└── src-tauri/
    ├── Cargo.toml / Cargo.lock
    ├── tauri.conf.json
    ├── DirectML.dll
    ├── capabilities/           Tauri 权限
    ├── icons/                  应用图标
    ├── models/                 内嵌离线 OCR 模型
    └── src/
        ├── lib.rs              截图会话、窗口、托盘与 Tauri 命令
        ├── capture.rs          抓屏与冻结帧
        ├── longshot.rs         滚动长截图
        ├── imaging.rs          编码、美化、缩放
        ├── settings.rs         设置与快捷键
        ├── history.rs          本地历史
        ├── ocr.rs              OCR
        ├── scan.rs             扫码
        ├── translation.rs      翻译
        ├── updater.rs          BumpAPI 验签更新
        └── clipboard.rs        Windows 剪贴板
```

## 更新发布

正式版本以发行版附件提供；只有安装器上传到公开 HTTPS 地址、附件可下载且 SHA-256 与本地文件一致后，才把版本号、`download_url`、`sha256`、说明和通道登记到 BumpAPI 正式应用。已验证的更新列表、哈希和实测记录保留在 [Release 说明](https://gitee.com/ctsq/SnapCard/releases) 中。

## 许可证与第三方

除明确标注的第三方组件外，SnapCard 原创代码与资源以 **GPL-3.0-only** 发布，完整条款见 [LICENSE](LICENSE)。

依赖项保留各自许可证，具体版本锁定在 `src-tauri/Cargo.lock`；随附 OCR 模型、Rust crates、WebView2 和 `DirectML.dll` 属于各自上游的第三方组件，不改变其原许可证。详见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。

欢迎提交 Issue 与 Pull Request；提交贡献即表示你同意以 GPL-3.0-only 许可该贡献。
