# 大肥鱼之家

[项目介绍](docs/introduction.md) · [与传统养鱼的对比](docs/dsh-comparison.md) · [后续发展目标（建议稿）](docs/product-goals.md)

大肥鱼之家是一款以 Rust 为核心的跨平台本地 AI 助手。日常聊天追求轻量，长期目标是让用户能像使用 DeepSeek Harness（DSH）一样配置心跳、自主任务和插件，并把编程委派给专用子智能体。第三方开发者也应能用公开接口实现同类插件。详见[自主能力与插件对等计划](docs/autonomy-parity.md)。

Android 提供原生界面；桌面端通过本地控制台运行。聊天历史和应用设置保存在本机，模型与 OneBot 渠道由用户配置。

无需登录即可使用。请在 Android「模型」或桌面端「连接与模型」中添加 API 连接或导入 AI 配置，并绑定聊天模型。

从旧版升级时，应用会清除本机的中转站登录凭据、自动配置的连接及其密钥、模型和绑定。独立添加的连接和聊天记录会保留。远端账号和密钥不受影响。

## 按需浏览

在 Agent 模式下启用工具，可说「逛逛 B 站，挑两个感兴趣的视频，读简介并给出原链接」或「打开 https://users.rust-lang.org/latest ，选一篇技术帖，读完后总结并附出处」。`browse_page` 每次打开一个公开 HTTPS 页面，滚动后返回可见文字和最多 20 条链接。Agent 可继续选链接阅读。询问模式下每页须确认，关闭工具后不可使用。网页内容只作资料，不自动写入长期记忆，也不转录视频或使用个人登录状态。

Android 按需使用独立进程里的系统 WebView，需支持代理覆盖。Windows、Linux 优先使用程序旁的 `browser/chrome.exe` 或 `browser/chrome`（需完整运行目录），也可使用系统 Edge、Chrome、Chromium，或用 `BLUE_ORCA_BROWSER` 指定浏览器可执行文件的绝对路径。一次只处理一页，单页最长 30 秒；完成、取消或超时即释放。普通聊天和静态阅读不启动浏览器。

## Android

从左侧栏进入「云端市场」。在「人格市场」按关键词、类型和排序浏览 [Persona Hub](https://api.mcour.homes:26555/persona/docs)，预览后可复制全文或另存为本地人格。在「我的人格」选择「用此人格新建会话」。导入不会覆盖同名人格或自动切换会话。

「插件市场」提供项目仓库中的「回声便签」。下载后核对权限并确认安装，再到「插件管理」授权。已有本地插件包仍可直接在「插件管理」导入。

开发第三方工具请看[插件开发与打包](docs/plugin-tools.md)。用一份清单定义手机和桌面表单、Agent 参数及每个工具的权限，或直接导入[任务卡示例](crates/bo-plugin/examples/task/package.json)。

在「设置 → 外观与壁纸」选择图片或静音循环视频，再打开系统壁纸预览。锁屏选项以系统提供的范围为准。下方可开启陀螺仪、组合动作与表情、调整强度和时长。启用的动作名称会发给聊天模型，最多 32 个。

背景图片按 EXIF 显示，视频按系统纹理矩阵显示，必要时可上下翻转或左右镜像。聊天及壁纸支持点头部、点身体、双击、长按松开和左右轻扫；壁纸触摸依赖启动器转发。

在「角色外观 → 衣橱」导入单角色 Live2D ZIP，切换聊天与壁纸形象，按部位换色、隐藏或替换透明 PNG。AI 回复气泡每页最多四行，每 5 秒翻页，末页自动收起。壁纸锁屏时隐藏气泡。播放语音时，角色会按声音起伏张嘴，模型需要有口型参数。

在「动作配音 → 编辑」导入音频，或用绑定的文字转语音模型合成。点头、微笑等动作提供可选台词，保存后触发动作随机播放一条。点悬浮球菜单的扬声器可切换「全部关闭 / 仅保留对话语音 / 全部打开」。语音交谈期间会暂停动作配音。

「Agent 设计」使用当前会话生成可编辑的时装、动作和配音草稿。也可直接粘贴 [角色设计 API v1 示例](docs/avatar-design-v1.md)。

在「设置 → 悬浮球」开启通知和悬浮窗权限。拖动调整位置，轻点展开菜单，长按说一句。语音和自由语音直接在球上显示声波，转写文字与回复在左侧以透明背景蓝字短暂显示。首次使用在线转写或目标变更时点球确认，长按取消。自由语音停顿 2 秒自动发送，朗读后继续收音。点球、点语音通知或熄屏可结束语音。普通截图经系统授权并预览确认后发送。「隐藏」仅持续到再次打开主应用。

「模型中心 → 语音转文字」默认使用内置 Vosk 普通话离线模型，首次使用自动解压，无需配置转写 API。录音留在本机，转写文本会发给当前会话。选择 NanoWhisper 在线时，只有一个启用连接且未绑定 STT 时使用 `gpt-4o-transcribe`；多个连接时须明确绑定支持 `audio/transcriptions` 的模型。单次语音也可切换为系统识别，此时自由语音仍使用本地中文。

「模型库 → 测试模型」可以选择聊天或文字转语音。已绑定文字转语音的模型默认使用语音测试，调用当前连接的 `audio/speech` 并保存测试音频供试听，不改变用途绑定。音色留空时，大肥鱼模型默认使用 `deepseek`，其他模型使用 `alloy`；服务商有专用音色时请自行填写。

语音对话的回复跟随「模型中心 → 文字转语音」绑定，独立于录音识别方式。已生成语音的回复直接播放，否则将回复正文发给绑定模型合成。未绑定时使用系统朗读；已绑定但合成失败时保留文字并显示原因。自由语音在整段播放结束后才恢复收音。

「设置 → 手机助手」可开启双音量键自由语音快捷方式。聊天顶部「接管」也可进入。两项功能均需在系统无障碍设置中启用手机助手，快捷键不启用接管。Android 11 及以上可输入任务开启接管，切换到目标应用后点「识别此屏」向视觉识图模型发送当前截图，逐次确认模拟点击。每次接管限一个应用、5 分钟、12 次点击，通知或悬浮条可停止。任务不会自动恢复，截图不进媒体库。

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
