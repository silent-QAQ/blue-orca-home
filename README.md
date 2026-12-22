# 大肥鱼之家

一个以 Rust 为核心的跨平台本地 AI 助手。Android 提供原生界面；桌面端通过本地控制台运行。聊天历史和应用设置保存在本机，模型、账号与 OneBot 渠道由用户配置。

## Android

在「设置 → 外观与壁纸」选择图片或静音循环视频，再打开系统壁纸预览。锁屏选项以系统提供的范围为准。下方可开启陀螺仪、组合动作与表情、调整强度和时长。启用的动作名称会发给聊天模型，最多 32 个。

在「设置 → 悬浮球」开启通知和悬浮窗权限。拖动调整位置，轻点展开菜单，长按调用系统语音识别并自动把识别结果发到当前会话。截图须经 Android 授权，预览后按「发送截图」才发给识图模型。「隐藏」仅持续到再次打开主应用，永久关闭请用设置开关。

Android 宿主为插件预留 `BallMenu.register(id, title) { ... }`。主线程注册，返回 `AutoCloseable`，停用或卸载时在主线程 `close()`；最多 3 个附加项，标题 1～4 字。此接口仅供宿主适配器使用，尚未向 Wasm 暴露，适配器执行前需重新核对插件授权。

- 克隆要求：`git clone --recurse-submodules https://github.com/silent-QAQ/blue-orca-home.git`，Android Termux 终端使用固定提交的两个 Apache-2.0 子模块。
- 构建要求：JDK 17、Android SDK 36、Android NDK 28.2.13676358、Rust stable 与 `cargo-ndk 4.1.2`。
- Windows：在 `android/` 运行 `.\gradlew.bat :app:testDebugUnitTest :app:assembleDebug`。
- Linux/macOS：在 `android/` 运行 `./gradlew :app:testDebugUnitTest :app:assembleDebug`。
- GitHub Releases 发布正式签名 APK。应用设置中的 GitHub 更新页会每日检查一次，可手动下载并验证发布包后交给 Android 安装器。签名和发布流程见 [`docs/github-release-updates.md`](docs/github-release-updates.md)。

## Rust

在仓库根目录运行：

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## 许可

本仓库源代码以 MIT 或 Apache-2.0 许可发布。第三方代码、素材与模型的说明见 [`NOTICE`](NOTICE) 和 [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md)。
