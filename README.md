# 大肥鱼之家

一个以 Rust 为核心的跨平台本地 AI 助手。Android 提供原生界面；桌面端通过本地控制台运行。聊天历史和应用设置保存在本机，模型、账号与 OneBot 渠道由用户配置。

## Android

- 克隆要求：`git clone --recurse-submodules https://github.com/silent-QAQ/blue-orca-home.git`，Android Termux 终端使用固定提交的两个 Apache-2.0 子模块。
- 构建要求：JDK 17、Android SDK 37、Android NDK 28.2.13676358、Rust stable 与 `cargo-ndk 4.1.2`。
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
