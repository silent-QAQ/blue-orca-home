# GitHub 发布与 Android 更新

仓库为 `silent-QAQ/blue-orca-home`。Android 发布使用 tag `v<versionName>-build<versionCode>`，例如 `v0.1.0-build11`。推送 tag 后，GitHub Actions 运行 Debug 单元测试并构建已签名 APK，创建 GitHub Release，同时上传 `blue-orca-home-android.apk`、`update.json` 和 `SHA256SUMS.txt`。tag 中的 build 号必须与 APK `versionCode` 相同。

## 公测分支

`release/public-beta` 的 `v0.2.0-beta.2-build23` 使用正式签名，标为公测并作为 Latest 供旧版的 `/releases/latest` 获取。此分支不包含小镇登录、游玩、网络代理、资源或服务端。更新说明见 [公测 2](public-beta-23.md) 和 [公测 1](public-beta-22.md)，意见入口见 [玩法预览](town-gameplay.md)。后续版本应使用高于 23 的构建号。

## 签名密钥

Android 包管理器要求安装包保持同一签名证书。正式 Release 使用独立 RSA keystore，不能把密钥提交到仓库；通过 GitHub Actions repository secrets 注入：

| Secret | 值 |
| --- | --- |
| `ANDROID_KEYSTORE_BASE64` | keystore 文件的 Base64 |
| `ANDROID_KEYSTORE_PASSWORD` | keystore 密码 |
| `ANDROID_KEY_ALIAS` | `blueorca-release` |
| `ANDROID_KEY_PASSWORD` | key 密码 |

仓库只有签名身份一致性校验，不能恢复遗失的私钥。专用 keystore 需要另行离线备份。首次正式发布的证书与构建 10 的 Android debug 证书不同，因此构建 10 不能直接覆盖升级到构建 11。先在构建 10 中导出备份，再卸载旧版、安装构建 11、导入备份；之后的正式 Release 可以直接覆盖升级。卸载会删除应用私有数据。

本机可以用相同 keystore 验证正式包：

```powershell
$env:ORCA_KEYSTORE_PATH = "app/release-keystore.jks"
$env:ORCA_KEYSTORE_PASSWORD = "<本机备份的密码>"
$env:ORCA_KEY_ALIAS = "blueorca-release"
$env:ORCA_KEY_PASSWORD = "<本机备份的密码>"
.\gradlew.bat --offline :app:testReleaseUnitTest :app:assembleRelease
```

不要把密码写入脚本、仓库文件或构建日志。Release workflow 从 Actions secrets 注入它们。本机 `android/app/release-keystore.jks` 被 `.gitignore` 忽略。

## 应用内更新

应用前台启动时每天最多自动检查一次 GitHub 最新 Release。设置页也能手动检查并获取更新。拉取前核对 package name、版本号、GitHub API 提供的 SHA-256、包签名证书和大小限制。手动下载由应用进程持有，切换页面或旋转屏幕后返回设置可查看进度、速度、预计时间与校验结果。完成后点击安装，不会在其他页面弹出安装器；终止应用进程后需要重新检查。开启自动测速时，并行读取 GitHub 官方、gh-proxy.com、ghfast.top、ghproxy.net、gh-proxy.org、fastgit.cc、gh.monlor.com、api.gitproxy.dev 各最多 256 KiB 的 APK 数据（合计最多读取 2 MiB 样本）。按 5 秒内成功取得样本的速度排序，下载或 SHA-256 校验失败后换源从头下载。官方即使测速未通过也保留为备用。新增的三条线路参考 [HiWiki 镜像列表](https://git.hiwiki.org/zh-CN/mirrors)，应用内置固定地址，不在线订阅镜像清单。关闭后只走官方。元数据从 GitHub API 获取，接口限流时尝试官方 Release 的 update.json。

验证成功后仍由 Android 安装器展示确认界面。用户需允许“大肥鱼之家安装未知应用”；应用不能绕过 Android 的安装确认。

## 首次发布

```powershell
git push origin main
git tag v0.1.0-build11
git push origin v0.1.0-build11
```

确认 `Signed Android release` workflow 成功后，检查 Release 中 APK、`update.json` 和 checksum 文件。构建 10 用户先导出备份并重装构建 11；后续更新在 Android 26+ 验证同证书覆盖升级和数据保留。
