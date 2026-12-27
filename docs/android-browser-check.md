# Android 离屏浏览验收

在 `android/` 下构建独立包名的应用和设备测试包：

```powershell
.\gradlew.bat :app:assembleDebug :app:assembleDebugAndroidTest -PorcaTownPreview=true
adb -s DEVICE install --no-streaming -r app/build/outputs/apk/debug/app-debug.apk
adb -s DEVICE install --no-streaming -r app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk
```

把 `DEVICE` 换成 `adb devices` 列出的目标设备。预览包 `com.blueorca.home.townpreview` 不覆盖正式应用。

验证按需绑定、主动取消和代理故障后的进程退出，不依赖外网。测试会自行启动一个设备本地代理并返回 502：

```powershell
adb -s DEVICE shell am instrument -w -e proxy_port 19371 -e lifecycle_only true com.blueorca.home.townpreview.test/com.blueorca.home.BrowserSmoke
```

验证完整读取时，先在宿主机启动仅允许 `CONNECT example.com:443` 的测试代理，再把端口映射到设备并执行同一用例：

```powershell
adb -s DEVICE reverse tcp:19371 tcp:19371
adb -s DEVICE shell am instrument -w -e proxy_port 19371 com.blueorca.home.townpreview.test/com.blueorca.home.BrowserSmoke
adb -s DEVICE reverse --remove tcp:19371
```

以输出中的 `PASS` 或 `FAIL` 判定结果。完整用例还会验证代理故障后，同一应用进程能连续读取两次 `Example Domain`。每次核对最终网址、标题和正文，并检查读取结束后私有 `:browse` 进程退出。设备测试直接检查 Android 服务，不包含 Rust 代理、Agent 调用或 B 站动态内容。

如需测内存，在独立测试设备上用 `adb -s DEVICE shell ps -A -o PID,NAME` 查找私有 `:browse` 和系统 WebView 渲染进程，再用 `adb -s DEVICE shell dumpsys meminfo PID` 读取各进程的 `TOTAL` PSS。用同一轮采样的数值相加，忽略采样时已退出的进程，并在用例结束后复查进程列表。雷电 Android 9、WebView 91 读取测试页时，两类进程的合计最高采样值约为 224 MiB；结束后均已退出。该结果不包含主应用内存，也未做同设备、同页面的浏览器对比。

## 定时浏览与记忆

关闭预览应用。从仓库根目录启动模拟模型 `py -u tools/android_browser_model.py 19372`，等待输出 `READY`。在另一终端运行：

```powershell
adb -s DEVICE reverse tcp:19372 tcp:19372
adb -s DEVICE shell am instrument -w -e model_port 19372 com.blueorca.home.townpreview.test/com.blueorca.home.BrowserSmoke
adb -s DEVICE reverse --remove tcp:19372
```

仅模型走宿主端口映射。网页请求使用应用内的 Rust 代理和 Android WebView，设备需能访问 `https://example.com/`。设备和模拟模型均须输出 `PASS`。用例创建临时数据目录，检查到期计划只运行一次、网页正文可读、浏览进程退出、带来源的笔记进入下一轮请求。测试主动触发计划检查，不覆盖锁屏后的后台调度。

实测公开站点时，启动模拟模型的命令可追加 `forum` 或 `bili`，设备命令不变。这两个模式只读，分别要求从 Rust 论坛列表进入主题并提取首帖正文、从 B 站首页进入视频并提取至少一条可见评论。以模拟模型的站点验收结果为准；仅返回网页标题、视频页面或登录提示均不算通过。

## 锁屏后的计划与通知停止操作

使用没有应用数据的独立预览包和无锁屏密码的测试设备；如果已有预览数据，先保留原数据，勿直接清除。Android 13 及以上需允许预览应用发通知。测试会写入两条本地计划和模拟模型配置，勿在日常使用的应用上运行。

```powershell
adb -s DEVICE shell am instrument -w -e background_plans true com.blueorca.home.townpreview.test/com.blueorca.home.BrowserSmoke
```

设备测试启动真实主界面、等长期计划通知出现，再退到桌面并关闭屏幕。测试不手动调用 `plan_tick`；它分别检查两次模型请求到达时屏幕已经关闭、主界面在后台，且到达时间在各自计划时刻起 10 秒内。第一次回复须写入历史；第二次在模拟模型阻塞时直接触发通知绑定的「停止全部任务」操作，检查通知消失、计划状态为「本轮已停止」、随后尝试送达的回复没有写入历史。两个计划仍启用，下一次运行已推进 5 分钟，重开应用后不重跑。

上述用例已在雷电 Android 9（API 28）通过。它验证的是短时间退到桌面和锁屏，不覆盖通知栏触控、从最近任务划掉、深度休眠、系统强制停止或实体手机的后台限制。
