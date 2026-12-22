# Blue Orca Home 开发补充说明

## 后续构建交付规则

涉及构建、跨平台产物或 Android APK 的改动，完成源码检查后，统一提交并推送到 GitHub，由仓库内的 GitHub Actions 负责构建和验证。不要把本机成功或失败当作最终构建结论，也不要因为本机缺少 SDK、Build Tools、NDK 或目标平台环境而修改项目配置绕过检查。

默认推送到 `main`，然后查看对应 Actions 的运行结果和日志。交付时记录工作流、job、commit、构建产物和失败步骤；只有 Actions 成功才把对应构建写成通过。若工作区存在用户未提交改动，先保留并明确列出，不擅自覆盖、回退或代替用户提交。

普通推送只触发源码验证和未签名构建，不创建 GitHub Release。只有用户明确要求发布，并且签名 Secrets 已准备好时，才创建 `v*-build<versionCode>` tag，触发发布工作流。发布前仍需核对包名、版本号、签名、SHA-256 和产物内容。

## Android 构建

本机如果缺少 Android SDK、平台包、Build Tools 或 NDK，不要修改项目配置来绕过构建，也不要关闭 SDK 自动安装。先完成源码检查，再把改动推送到 `main`，由 `.github/workflows/source.yml` 的 `android` job 在 GitHub Actions 中安装固定版本并执行：

```sh
cd android
bash ./gradlew --no-daemon :app:testDebugUnitTest
cd ..
python tools/package_release.py android
```

该工作流只做源码验证和未签名 APK 构建，不需要签名密钥，也不会创建 GitHub Release。只有用户明确要求发布，并且已经准备好签名 Secrets 时，才创建形如 `v*-build<versionCode>` 的 tag，触发 `.github/workflows/release-android.yml`。

推送后检查 Actions 的 `Source verification / android` 结果。失败时记录具体步骤和日志原因；不要把本地缺少 SDK 当作代码验证通过。桌面和 Rust 检查仍按根目录开发指南执行。
