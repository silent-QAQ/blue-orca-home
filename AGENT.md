# Blue Orca Home 开发补充说明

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
