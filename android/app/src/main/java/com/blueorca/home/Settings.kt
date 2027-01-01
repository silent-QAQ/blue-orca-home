package com.blueorca.home

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogProperties
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import kotlin.math.roundToInt

@Composable
internal fun PerformanceSettings(back: () -> Unit) {
    val context = androidx.compose.ui.platform.LocalContext.current
    val am = remember(context) { context.getSystemService(android.app.ActivityManager::class.java) }
    var revision by remember { mutableIntStateOf(0) }
    var mode by remember { mutableStateOf(Performance.selected) }
    var pss by remember { mutableLongStateOf(0L) }
    LaunchedEffect(Unit) {
        while (isActive) {
            pss = withContext(kotlinx.coroutines.Dispatchers.IO) { android.os.Debug.getPss() }
            revision++
            delay(5000)
        }
    }
    val budget = remember(revision) { Performance.current }
    val cached = remember(revision) { Performance.cachedBytes }
    BackHandler { back() }
    Column(Modifier.fillMaxSize().safeDrawingPadding().padding(horizontal = 16.dp),
        horizontalAlignment = Alignment.CenterHorizontally) {
        Row(Modifier.widthIn(max = 580.dp).fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            SidebarButton()
            TextButton(onClick = back) { Text("返回设置") }
            Text(AppPage.Performance.title, Modifier.weight(1f), fontWeight = FontWeight.Bold,
                style = MaterialTheme.typography.titleLarge)
        }
        Column(Modifier.widthIn(max = 580.dp).fillMaxWidth().weight(1f).verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(12.dp)) {
            ChatCard {
                Text("画质与资源", fontWeight = FontWeight.Bold)
                Text("自动 · ${Performance.automatic.title}（${am?.memoryClass ?: 0} MB 应用堆）", color = chatMuted)
                ChatChoice("性能模式", mode?.name ?: "auto", listOf(
                    "auto" to "自动（推荐）",
                    Budget.Small.name to "省内存",
                    Budget.Medium.name to "均衡",
                    Budget.Full.name to "高画质"
                ), true) { selected ->
                    mode = Budget.entries.find { it.name == selected }
                    Performance.choose(context, mode)
                    revision++
                }
                Text(when (budget) {
                    Budget.Small -> "Live2D 最高约 12 帧，图片缓存最多 6 MiB，聊天窗口 24 条；语音模型在识别后释放。"
                    Budget.Medium -> "Live2D 最高约 16 帧，图片缓存最多 12 MiB，聊天窗口 40 条；语音模型闲置 15 秒后释放。"
                    Budget.Full -> "Live2D 最高 20 帧，图片缓存最多 24 MiB，聊天窗口 48 条；语音模型闲置 45 秒后释放。"
                }, color = chatMuted, style = MaterialTheme.typography.bodySmall)
                Text("内存压力发生后会临时切换到省内存模式。", color = chatMuted, style = MaterialTheme.typography.bodySmall)
            }
            ChatCard {
                Text("资源状态", fontWeight = FontWeight.Bold)
                Text("图片缓存 ${(cached / 1048576f).let { "%.1f".format(it) }} / ${budget.cacheMiB} MiB", color = chatMuted)
                if (pss > 0) Text("主进程内存（PSS）约 ${pss / 1024} MiB · 每 5 秒刷新", color = chatMuted)
                Text("网页读取结束后自动销毁 WebView。清理不删除聊天和原图，下一次本地识别可能稍慢。", color = chatMuted, style = MaterialTheme.typography.bodySmall)
                TextButton(onClick = { Performance.trim(false); revision++ }) { Text("清理空闲图片与语音资源") }
            }
        }
    }
}

@Composable
internal fun SettingsMenu(scroll: ScrollState, open: (AppPage) -> Unit, back: () -> Unit) {
    Column(Modifier.fillMaxSize().safeDrawingPadding().padding(horizontal = 16.dp),
        horizontalAlignment = Alignment.CenterHorizontally) {
        Row(Modifier.widthIn(max = 580.dp).fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            SidebarButton()
            TextButton(onClick = back) { Text("返回聊天") }
            Text("设置", style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
        }
        Column(Modifier.widthIn(max = 580.dp).fillMaxWidth().verticalScroll(scroll).padding(vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp)) {
            SettingsGroup("通用", listOf(AppPage.Preferences, AppPage.Performance, AppPage.Privacy), open)
            SettingsGroup("显示与壁纸", listOf(AppPage.Appearance), open)
            SettingsGroup("数据与渠道", listOf(AppPage.Channels, AppPage.Backup), open)
            QqGroupReplySettings()
            BallSettings()
            PhoneControlSettings()
            GithubUpdateSettings()
            SettingsGroup("应用信息", listOf(AppPage.About), open)
        }
    }
}

internal fun android.content.Context.qqGroupReplyPrefs() =
    getSharedPreferences("qq_group_reply", android.content.Context.MODE_PRIVATE)

@Composable
private fun QqGroupReplySettings() {
    val prefs = androidx.compose.ui.platform.LocalContext.current.qqGroupReplyPrefs()
    var enabled by remember(prefs) { mutableStateOf(prefs.getBoolean("enabled", false)) }
    var groups by remember(prefs) { mutableStateOf(prefs.getString("groups", "").orEmpty()) }
    var names by remember(prefs) { mutableStateOf(prefs.getString("names", "").orEmpty()) }
    ChatCard {
        Text("QQ 群聊回复", fontWeight = FontWeight.Bold)
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("回复白名单群内的 @ 消息", Modifier.weight(1f))
            Switch(checked = enabled, onCheckedChange = {
                enabled = it
                prefs.edit().putBoolean("enabled", it).apply()
            })
        }
        if (enabled) {
            OutlinedTextField(groups, {
                groups = it
                prefs.edit().putString("groups", it).apply()
            }, Modifier.fillMaxWidth(), label = { Text("群号白名单，逗号分隔") })
            OutlinedTextField(names, {
                names = it
                prefs.edit().putString("names", it).apply()
            }, Modifier.fillMaxWidth(), label = { Text("点名称呼（选填，逗号分隔）") })
        }
        Text("名单留空时不回复群消息。修改在下次启动渠道时生效。", color = chatMuted)
    }
}

@Composable
private fun BallSettings() {
    val context = androidx.compose.ui.platform.LocalContext.current
    val home = (context.applicationContext as OrcaApplication).home
    var issue by remember { mutableStateOf("") }
    val notify = androidx.activity.compose.rememberLauncherForActivityResult(
        androidx.activity.result.contract.ActivityResultContracts.RequestPermission()
    ) { ok ->
        if (ok && context.canNotify()) home.setEnabled(BackgroundTask.Ball, true)
        else issue = "请在后台运行与隐私中开启通知。"
    }
    fun enable() {
        if (context.canNotify()) home.setEnabled(BackgroundTask.Ball, true)
        else if (android.os.Build.VERSION.SDK_INT >= 33) notify.launch(android.Manifest.permission.POST_NOTIFICATIONS)
        else issue = "请在后台运行与隐私中开启通知。"
    }
    val overlay = androidx.activity.compose.rememberLauncherForActivityResult(
        androidx.activity.result.contract.ActivityResultContracts.StartActivityForResult()
    ) {
        if (android.provider.Settings.canDrawOverlays(context)) enable()
        else issue = "请允许大肥鱼之家显示在其他应用上层。"
    }
    ChatCard {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("悬浮球", Modifier.weight(1f), fontWeight = FontWeight.Bold)
            Switch(home.enabled(BackgroundTask.Ball), { on ->
                issue = ""
                if (!on) home.setEnabled(BackgroundTask.Ball, false)
                else if (android.provider.Settings.canDrawOverlays(context)) enable()
                else runCatching {
                    overlay.launch(android.content.Intent(android.provider.Settings.ACTION_MANAGE_OVERLAY_PERMISSION,
                        android.net.Uri.parse("package:${context.packageName}")))
                }.onFailure { issue = "请在系统设置中允许悬浮窗。" }
            })
        }
        Text("按住「语音」或长按悬浮球说话，松开发送。自由语音停顿 2 秒后发送，朗读结束再听下一句。点球结束语音。", color = chatMuted)
        val prefs = context.livePrefs()
        var noiseGate by remember(prefs) { mutableStateOf(prefs.noiseGateEnabled()) }
        var db by remember(prefs) { mutableIntStateOf(prefs.gateDb()) }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("语音降噪", Modifier.weight(1f))
            Switch(noiseGate, {
                noiseGate = it
                prefs.edit().putBoolean("voice_noise_gate", it).apply()
            })
        }
        if (noiseGate) {
            Text("降噪阈值  $db dBFS")
            Slider(value = db.toFloat(), onValueChange = {
                val next = it.roundToInt().coerceIn(gateRange)
                if (next != db) {
                    db = next
                    prefs.edit().putInt("voice_gate_db", next).apply()
                }
            }, valueRange = gateRange.first.toFloat()..gateRange.last.toFloat(),
                steps = gateRange.last - gateRange.first - 1)
            Text("低于阈值的声音按静音处理。底噪多时向右调，轻声说话听不清时向左调。", color = chatMuted)
            if (SpeechMode.read(prefs) == SpeechMode.System)
                Text("系统识别无法过滤录音。开启降噪后，普通语音改用本地中文识别。", color = chatMuted)
        }
        if (issue.isNotEmpty()) Text(issue, color = chatMuted)
        Row {
            VisualPicker(Visual.Ball, "更换球图标") { issue = "图标已更新" }
            TextButton(onClick = {
                context.visualFile(Visual.Ball).delete()
                context.livePrefs().edit().putLong("ball_revision", System.nanoTime()).apply()
                issue = ""
            }) { Text("恢复默认图标") }
        }
    }
}

@Composable
internal fun AppearanceSettings(back: () -> Unit) {
    BackHandler { back() }
    Column(Modifier.fillMaxSize().safeDrawingPadding().imePadding().padding(horizontal = 16.dp),
        horizontalAlignment = Alignment.CenterHorizontally) {
        Row(Modifier.widthIn(max = 580.dp).fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            SidebarButton()
            TextButton(onClick = back) { Text("返回设置") }
            Text(AppPage.Appearance.title, Modifier.weight(1f), fontWeight = FontWeight.Bold,
                style = MaterialTheme.typography.titleLarge)
        }
        val home = (androidx.compose.ui.platform.LocalContext.current.applicationContext as OrcaApplication).home
        if (home.visible) FishBackground(Modifier.widthIn(max = 580.dp).fillMaxWidth().fillMaxHeight(.28f), false, preview = true)
        Column(Modifier.widthIn(max = 580.dp).fillMaxWidth().weight(1f)
            .verticalScroll(rememberScrollState()).padding(vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Live2dSettings()
        }
    }
}

@Composable
private fun GithubUpdateSettings() {
    val context = androidx.compose.ui.platform.LocalContext.current
    val prefs = remember(context) { context.getSharedPreferences("github_updates", android.content.Context.MODE_PRIVATE) }
    var auto by remember { mutableStateOf(prefs.getBoolean("auto_check", true)) }
    var accelerate by remember { mutableStateOf(prefs.getBoolean("accelerate", true)) }
    val state by UpdateDownload.state.collectAsState()
    var installMessage by remember(state.apk) { mutableStateOf("") }
    ChatCard {
        Text("GitHub 更新", fontWeight = FontWeight.Bold)
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("每天自动检查更新", Modifier.weight(1f))
            Switch(auto, { auto = it; prefs.edit().putBoolean("auto_check", it).apply() })
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("自动测速选源", Modifier.weight(1f))
            Switch(accelerate, { accelerate = it; prefs.edit().putBoolean("accelerate", it).apply() }, enabled = !state.busy)
        }
        Text(if (accelerate) "下载前比较 GitHub 官方和 ${GithubUpdate.mirrorCount} 个加速源，测速最多读取 ${updateSize(GithubUpdate.sampleBudgetBytes)}。" else "仅使用 GitHub 官方下载。",
            color = chatMuted, style = MaterialTheme.typography.bodySmall)
        if (state.message.isNotBlank()) Text(state.message, fontWeight = FontWeight.Medium)
        if (state.version.isNotBlank()) Text(state.version, color = chatMuted)
        if (state.total > 0L) {
            val fraction = (state.bytes.toDouble() / state.total).coerceIn(0.0, 1.0)
            LinearProgressIndicator(progress = { fraction.toFloat() }, modifier = Modifier.fillMaxWidth())
            Text("${(fraction * 100).toInt()}%  ·  ${updateSize(state.bytes)} / ${updateSize(state.total)}")
            if (state.rate > 0) {
                val seconds = (state.total - state.bytes + state.rate - 1) / state.rate
                Text("${updateSize(state.rate)}/s  ·  预计还需 ${seconds/60} 分 ${seconds%60} 秒", color = chatMuted)
            }
        } else if (state.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        if (state.busy) {
            Text("切换页面不会中断，完成后可回到这里安装。", style = MaterialTheme.typography.bodySmall, color = chatMuted)
            OutlinedButton(onClick = UpdateDownload::cancel, enabled = !state.cancelling) { Text("取消更新") }
        } else {
            state.apk?.let { apk ->
                Button(onClick = {
                    try {
                        if (!context.packageManager.canRequestPackageInstalls()) {
                            context.startActivity(android.content.Intent(android.provider.Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES)
                                .setData(android.net.Uri.parse("package:${context.packageName}")))
                            installMessage = "允许安装后返回这里，再点安装即可，无需重新下载。"
                        } else {
                            GithubUpdate.launchInstaller(context, apk)
                            installMessage = "请在 Android 安装器中确认。"
                        }
                    } catch (_: Exception) { installMessage = "无法打开安装器，请检查安装权限或重新获取更新。" }
                }, modifier = Modifier.fillMaxWidth()) { Text("安装已验证的更新") }
                if (installMessage.isNotEmpty()) Text(installMessage, color = chatMuted)
            }
            OutlinedButton(onClick = { UpdateDownload.start(context.applicationContext, accelerate) }, modifier = Modifier.fillMaxWidth()) {
                Text(if (state.apk == null) "检查并获取 GitHub 更新" else "重新检查更新")
            }
        }
    }
}

internal fun updateSize(bytes: Long): String = when {
    bytes < 1024 -> "$bytes B"
    bytes < 1024 * 1024 -> java.lang.String.format(java.util.Locale.ROOT, "%.1f KiB", bytes / 1024.0)
    else -> java.lang.String.format(java.util.Locale.ROOT, "%.2f MiB", bytes / 1048576.0)
}

@Composable
private fun SettingsGroup(label: String, pages: List<AppPage>, open: (AppPage) -> Unit) {
    Text(label, color = chatMuted, style = MaterialTheme.typography.labelLarge)
    Surface(color = Color.White, shape = MaterialTheme.shapes.large) {
        Column {
            pages.forEachIndexed { index, page ->
                if (index != 0) HorizontalDivider(Modifier.padding(horizontal = 16.dp))
                Row(Modifier.fillMaxWidth().clickable { open(page) }.padding(horizontal = 20.dp, vertical = 17.dp),
                    verticalAlignment = Alignment.CenterVertically) {
                    Text(page.title, Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
                    Text("›", Modifier.clearAndSetSemantics {}, color = chatMuted, style = MaterialTheme.typography.titleLarge)
                }
            }
        }
    }
}

private val permissions = listOf("off" to "关闭", "ask" to "逐次询问", "full" to "完全允许")

@Composable
internal fun ConversationSettings(path: String, back: () -> Unit) {
    val scope = rememberCoroutineScope()
    var revision by remember { mutableStateOf<Long?>(null) }
    var permission by remember { mutableStateOf("off") }
    var autoDiary by remember { mutableStateOf(false) }
    var thinking by remember { mutableStateOf(false) }
    var tokens by remember { mutableStateOf("") }
    var sharedLines by remember { mutableStateOf("") }
    var recallTokens by remember { mutableStateOf("") }
    var confirm by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var issue by remember { mutableStateOf<String?>(null) }
    val limit = tokens.toIntOrNull() ?: 0
    val lines = sharedLines.toIntOrNull() ?: -1
    val recall = recallTokens.toIntOrNull() ?: -1
    val valid = limit in 1024..2097152 && lines in 0..1000 && recall in 0..4000
    fun update(save: Boolean) {
        if (busy) return
        busy = true
        issue = null
        scope.launch {
            try {
                if (save) {
                    orcaCall(path, chatRequest("save_settings", "revision" to revision, "permission" to permission,
                        "auto_diary" to autoDiary, "thinking" to thinking, "context_tokens" to limit,
                        "facts_max_lines" to lines, "recall_tokens" to recall))
                    back()
                } else {
                    val settings = JSONObject(orcaCall(path, chatRequest("get_settings")))
                    permission = settings.getString("permission")
                    autoDiary = settings.getBoolean("auto_diary")
                    thinking = settings.getBoolean("thinking")
                    tokens = settings.getInt("context_tokens").toString()
                    sharedLines = settings.optInt("facts_max_lines", 100).toString()
                    recallTokens = settings.optInt("recall_tokens", 800).toString()
                    revision = settings.getLong("revision")
                }
            } catch (e: Exception) { issue = chatError(e) }
            finally { busy = false }
        }
    }
    LaunchedEffect(path) { update(false) }
    BackHandler { if (!busy) back() }
    Column(Modifier.fillMaxSize().safeDrawingPadding().imePadding().padding(horizontal = 16.dp),
        horizontalAlignment = Alignment.CenterHorizontally) {
        Row(Modifier.widthIn(max = 580.dp).fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            SidebarButton()
            TextButton(onClick = back, enabled = !busy) { Text("返回") }
            Text(AppPage.Preferences.title, Modifier.weight(1f), fontWeight = FontWeight.Bold,
                style = MaterialTheme.typography.titleMedium)
            TextButton(onClick = { update(false) }, enabled = !busy) { Text("刷新") }
        }
        if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        Column(Modifier.widthIn(max = 580.dp).fillMaxWidth().verticalScroll(rememberScrollState()).padding(vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)) {
            issue?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            if (revision != null) {
                ChatCard {
                    Text("Agent 和 Linux 工具权限", fontWeight = FontWeight.Bold)
                    ChatChoice("权限", permission, permissions, !busy) { permission = it }
                    Text(when (permission) {
                        "off" -> "不允许模型调用工具。"
                        "ask" -> "需要审批时弹窗展示操作详情，超时自动拒绝。"
                        else -> "允许模型直接调用已开放的工具，操作前可能不再询问。"
                    }, color = chatMuted)
                }
                ChatCard {
                    Text("模型默认值", fontWeight = FontWeight.Bold)
                    Text("在模型库中单独设置的上下文和思考模式优先。", color = chatMuted,
                        style = MaterialTheme.typography.bodySmall)
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text("默认开启思考", Modifier.weight(1f))
                        Switch(thinking, { thinking = it }, enabled = !busy)
                    }
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text("自动生成日记", Modifier.weight(1f))
                        Switch(autoDiary, { autoDiary = it }, enabled = !busy)
                    }
                    Text("生成日记时会将相关对话发送给模型，可能消耗额度。", color = chatMuted,
                        style = MaterialTheme.typography.bodySmall)
                    OutlinedTextField(tokens, { tokens = it }, Modifier.fillMaxWidth(), enabled = !busy,
                        singleLine = true, isError = limit !in 1024..2097152, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                        label = { Text("上下文长度（Token）") }, supportingText = { Text("1024 至 2097152，默认 12000") })
                }
                ChatCard {
                    Text("记忆", fontWeight = FontWeight.Bold)
                    OutlinedTextField(sharedLines, { sharedLines = it }, Modifier.fillMaxWidth(), enabled = !busy,
                        singleLine = true, isError = lines !in 0..1000, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                        label = { Text("共享事实候选行数") }, supportingText = { Text("0 至 1000，默认 100。设为 0 可隐藏共享事实，仍保留本会话的独立事实。") })
                    OutlinedTextField(recallTokens, { recallTokens = it }, Modifier.fillMaxWidth(), enabled = !busy,
                        singleLine = true, isError = recall !in 0..4000, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                        label = { Text("记忆召回预算（Token）") }, supportingText = {
                            Text("0 至 4000，默认 800。设为 0 会关闭按当前消息召回的事实和历史。实际用量最多为上下文长度的三分之一。")
                        })
                }
                Button(onClick = { if (permission == "full") confirm = true else update(true) },
                    enabled = !busy && valid && permissions.any { it.first == permission }, modifier = Modifier.fillMaxWidth()) {
                    Text("保存以上对话设置")
                }
                InteractionSettings(path)
                PeopleSettings(path)
            }
        }
    }
    if (confirm) ChatConfirm("确认完全允许？", "模型可以直接写入当前会话的事实。已开启的 Linux 工具可在聊天和 Agent 中自动执行，结果发送给模型。Wasm 插件仍须逐次确认。",
        "确认开启", { confirm = false }) { confirm = false; update(true) }
}

@Composable
private fun InteractionSettings(path: String) {
    val scope = rememberCoroutineScope()
    var mode by remember(path) { mutableStateOf("") }
    var port by remember(path) { mutableStateOf("9271") }
    var token by remember(path) { mutableStateOf("") }
    var reverse by remember(path) { mutableStateOf(false) }
    var reverseUrl by remember(path) { mutableStateOf("") }
    var status by remember(path) { mutableStateOf(JSONObject()) }
    var issue by remember(path) { mutableStateOf("") }
    var busy by remember(path) { mutableStateOf(false) }
    suspend fun refresh() {
        mode = JSONObject(orcaCall(path, chatRequest("get_settings"))).string("runtime_mode")
        status = JSONObject(orcaCall(path, chatRequest("interaction_status")))
    }
    fun update(request: JSONObject? = null) {
        if (busy) return
        busy = true
        issue = ""
        scope.launch {
            try {
                if (request != null) orcaCall(path, request)
                refresh()
            } catch (e: Exception) { issue = chatError(e) }
            finally { busy = false }
        }
    }
    LaunchedEffect(path) { update() }
    Text("运行模式", style = MaterialTheme.typography.titleMedium)
    Text(if (mode == "interaction") "仅交互：消息由外部 OneBot Agent 回复" else "内核：使用内置 Agent")
    OutlinedButton(enabled = !busy && mode.isNotEmpty(), onClick = {
        update(chatRequest("save_settings", "runtime_mode" to if (mode == "interaction") "kernel" else "interaction"))
    }) { Text(if (mode == "interaction") "切换到内核" else "切换到仅交互") }
    if (mode == "interaction") {
        if (status.flag("running")) {
            Text(status.string("url"))
            val reverseRunning = status.string("transport") == "reverse"
            Text(if (status.flag("connected")) "外部 Agent 已连接" else if (reverseRunning) "正在连接电脑端，失败会自动重试" else "等待外部 Agent 连接")
            OutlinedButton(enabled = !busy, onClick = { update(chatRequest("interaction_stop")) }) { Text("停止网关") }
            if (!reverseRunning) InteractionTunnelSettings(path, status.string("url"))
        } else {
            Row {
                TextButton(enabled = !busy, onClick = { reverse = false }) { Text(if (!reverse) "✓ 正向 WebSocket" else "正向 WebSocket") }
                TextButton(enabled = !busy, onClick = { reverse = true }) { Text(if (reverse) "✓ 反向 WebSocket" else "反向 WebSocket") }
            }
            if (reverse) {
                OutlinedTextField(reverseUrl, { reverseUrl = it }, singleLine = true, label = { Text("电脑端 WSS 地址") },
                    placeholder = { Text("wss://agent.example.com/onebot/v11/ws") })
            } else {
                OutlinedTextField(port, { port = it }, singleLine = true, label = { Text("OneBot 本机端口") })
            }
            OutlinedTextField(token, { token = it }, singleLine = true, label = { Text("OneBot 访问令牌") },
                visualTransformation = androidx.compose.ui.text.input.PasswordVisualTransformation())
            val addressReady = if (reverse) reverseUrl.isNotBlank() else (port.toIntOrNull() ?: 0) in 1024..65535
            Button(enabled = !busy && addressReady && token.length in 24..128, onClick = {
                val request = if (reverse) chatRequest("interaction_reverse_start", "url" to reverseUrl.trim(), "token" to token)
                    else chatRequest("interaction_start", "port" to port.toIntOrNull(), "token" to token)
                token = ""
                update(request)
            }) { Text(if (reverse) "连接电脑端 Agent" else "启动网关") }
        }
    }
    TextButton(enabled = !busy, onClick = { update() }) { Text("刷新运行状态") }
    if (issue.isNotEmpty()) Text(issue, color = MaterialTheme.colorScheme.error)
}

@Composable
private fun InteractionTunnelSettings(path: String, gatewayUrl: String) {
    val scope = rememberCoroutineScope()
    val context = androidx.compose.ui.platform.LocalContext.current
    var expanded by remember(path, gatewayUrl) { mutableStateOf(false) }
    var host by remember(path) { mutableStateOf("") }
    var user by remember(path) { mutableStateOf("") }
    var ssh by remember(path) { mutableStateOf("22") }
    var relay by remember(path) { mutableStateOf("9271") }
    var result by remember(path, gatewayUrl) { mutableStateOf<JSONObject?>(null) }
    var issue by remember(path, gatewayUrl) { mutableStateOf("") }
    var busy by remember(path, gatewayUrl) { mutableStateOf(false) }
    fun copy(label: String, value: String) {
        val clipboard = context.getSystemService(android.content.ClipboardManager::class.java)
        clipboard?.setPrimaryClip(android.content.ClipData.newPlainText(label, value))
    }
    TextButton(onClick = { expanded = !expanded }) { Text("内网穿透（SSH）") }
    if (expanded) {
        Text("使用已有的 SSH 中转服务器。在网关设备（如手机上的 Termux）和 Agent 设备各运行一条命令。")
        OutlinedTextField(host, { host = it; result = null }, enabled = !busy, singleLine = true, label = { Text("中转服务器") })
        OutlinedTextField(user, { user = it; result = null }, enabled = !busy, singleLine = true, label = { Text("SSH 用户名") })
        OutlinedTextField(ssh, { ssh = it; result = null }, enabled = !busy, singleLine = true, label = { Text("SSH 端口") })
        OutlinedTextField(relay, { relay = it; result = null }, enabled = !busy, singleLine = true, label = { Text("中转端口") })
        Button(enabled = !busy && host.isNotBlank() && user.isNotBlank() && (ssh.toIntOrNull() ?: 0) in 1..65535 && (relay.toIntOrNull() ?: 0) in 1024..65535, onClick = {
            val request = chatRequest("interaction_tunnel", "host" to host, "user" to user,
                "ssh_port" to ssh.toIntOrNull(), "relay_port" to relay.toIntOrNull())
            busy = true
            issue = ""
            result = null
            scope.launch {
                try { result = JSONObject(orcaCall(path, request)) }
                catch (e: Exception) { issue = chatError(e) }
                finally { busy = false }
            }
        }) { Text("生成连接配置") }
        result?.let { data ->
            TextButton(onClick = { copy("网关设备命令", data.string("publish")) }) { Text("复制网关设备命令") }
            TextButton(onClick = { copy("Agent 设备命令", data.string("connect")) }) { Text("复制 Agent 设备命令") }
            Text(data.string("url"))
            TextButton(onClick = { copy("Agent 连接地址", data.string("url")) }) { Text("复制 Agent 连接地址") }
            Text("Agent 继续使用网关原来的访问令牌。两条 SSH 连接须保持打开。")
        }
        if (issue.isNotEmpty()) Text(issue, color = MaterialTheme.colorScheme.error)
    }
}

private data class ToolApproval(
    val id: String, val session: String, val name: String, val detail: String,
    val input: String?, val permissions: List<String>
)

@Composable
internal fun ApprovalDialog(path: String, channelRunning: Boolean) {
    val turns by activeTurns.collectAsState()
    if (turns <= 0 && !channelRunning) return
    var pending by remember(path) { mutableStateOf<ToolApproval?>(null) }
    var submitting by remember { mutableStateOf(false) }
    var generation by remember { mutableIntStateOf(0) }
    var issue by remember { mutableStateOf<String?>(null) }
    var pollFailed by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    // Restart polling after a decision so stale in-flight results cannot reopen the old dialog.
    LaunchedEffect(path, submitting, generation) {
        if (submitting) return@LaunchedEffect
        val current = generation
        while (isActive) {
            try {
                val first = JSONArray(orcaCall(path, chatRequest("approvals"))).optJSONObject(0)
                if (current != generation) return@LaunchedEffect
                val next = first?.let {
                    val choices = it.optJSONArray("permissions") ?: JSONArray()
                    ToolApproval(it.getString("id"), it.getString("session_id"), it.getString("name"),
                        it.getString("detail"), it.optJSONObject("plugin")?.getString("input"),
                        List(choices.length()) { index -> choices.getString(index) })
                }
                if (pending?.id != next?.id) issue = null
                pending = next
                pollFailed = false
            } catch (e: Exception) {
                if (e is kotlinx.coroutines.CancellationException) throw e
                pollFailed = true
            }
            delay(if (pollFailed) 2000L else 600L)
        }
    }
    val request = pending
    if (request == null) {
        if (pollFailed) Box(Modifier.fillMaxWidth().safeDrawingPadding().padding(12.dp)) {
            Surface(color = MaterialTheme.colorScheme.errorContainer, shape = MaterialTheme.shapes.medium) {
                Text("无法获取工具审批，正在重试。", Modifier.padding(12.dp))
            }
        }
        return
    }
    var selected by remember(request.id) { mutableStateOf(emptySet<String>()) }
    fun decide(allow: Boolean) {
        if (submitting || pending?.id != request.id) return
        submitting = true
        generation++
        issue = null
        scope.launch {
            try {
                val approved = if (allow) JSONArray(selected.toList()) else JSONArray()
                orcaCall(path, chatRequest("decide", "id" to request.id, "allow" to allow, "approved" to approved))
                pending = null
            } catch (e: Exception) { issue = chatError(e) }
            finally { submitting = false }
        }
    }
    key(request.id) {
        AlertDialog(onDismissRequest = { decide(false) }, properties = DialogProperties(dismissOnClickOutside = false),
            title = { Text("允许此次工具调用？") },
            text = {
                Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Text(request.name, fontWeight = FontWeight.Bold)
                    Text("会话编号 ${request.session}", color = chatMuted, style = MaterialTheme.typography.bodySmall)
                    Text(request.detail)
                    request.input?.let { input ->
                        Text("提交给插件的内容（JSON 字符串）", fontWeight = FontWeight.Bold)
                        Surface(color = MaterialTheme.colorScheme.surfaceVariant, shape = MaterialTheme.shapes.small) {
                            Text(JSONObject.quote(input), Modifier.fillMaxWidth().padding(10.dp))
                        }
                        if (request.permissions.isNotEmpty()) Text("勾选本次允许的权限", fontWeight = FontWeight.Bold)
                        request.permissions.forEach { permission ->
                            val checked = permission in selected
                            Row(Modifier.fillMaxWidth().clickable(enabled = !submitting) {
                                selected = if (checked) selected - permission else selected + permission
                            }, verticalAlignment = Alignment.CenterVertically) {
                                Checkbox(checked = checked, onCheckedChange = null, enabled = !submitting)
                                Text(when (permission) {
                                    "kv" -> "读写插件独立存储"
                                    "config" -> "读取插件设置"
                                    else -> "联网访问 " + permission.removePrefix("net:")
                                }, Modifier.padding(8.dp))
                            }
                        }
                    }
                    Text("仅适用于本次调用。超时或按返回键将拒绝。", color = chatMuted)
                    if (pollFailed) Text("审批状态暂时无法更新。", color = MaterialTheme.colorScheme.error)
                    issue?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                }
            },
            dismissButton = { TextButton(onClick = { decide(false) }, enabled = !submitting) { Text("拒绝") } },
            confirmButton = { TextButton(onClick = { decide(true) }, enabled = !submitting && !pollFailed) { Text("允许一次") } })
    }
}

@Composable
private fun PeopleSettings(path: String) {
    val scope = rememberCoroutineScope()
    val fields = mapOf("qq" to "主人 QQ 号", "wechat" to "微信号", "bilibili_uid" to "哔哩哔哩 UID",
        "phone" to "手机号", "address" to "住址", "birthday" to "生日（YYYY-MM-DD）")
    val values = remember(path) { mutableStateMapOf<String, String>() }
    var revision by remember(path) { mutableStateOf<Long?>(null) }
    var enabled by remember { mutableStateOf(true) }
    var share by remember { mutableStateOf(false) }
    var ownerChat by remember(path) { mutableStateOf(false) }
    var pauseQQ by remember(path) { mutableStateOf(false) }
    var transientQQ by remember(path) { mutableStateOf(false) }
    var allow by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var status by remember { mutableStateOf("") }
    fun update(save: Boolean) {
        if (busy) return
        busy = true
        scope.launch {
            try {
                val ids = allow.split(Regex("[,，、\\s]+")).filter { it.isNotBlank() }.distinct()
                val req = if (save) chatRequest("save_people", "owner" to JSONObject(values.mapValues { it.value.trim() }),
                    "owner_chat_memory" to ownerChat, "qq_paused" to pauseQQ, "qq_transient" to transientQQ,
                    "qq_allowlist" to JSONArray(ids), "share_owner" to share, "enabled" to enabled, "revision" to revision)
                    else chatRequest("get_people")
                val cfg = JSONObject(orcaCall(path, req))
                revision = cfg.getLong("revision")
                enabled = cfg.getBoolean("enabled")
                share = cfg.getBoolean("share_owner")
                ownerChat = cfg.getBoolean("owner_chat_memory")
                pauseQQ = cfg.getBoolean("qq_paused")
                transientQQ = cfg.getBoolean("qq_transient")
                val list = cfg.getJSONArray("qq_allowlist")
                allow = List(list.length()) { list.getString(it) }.joinToString(", ")
                fields.keys.forEach { values[it] = cfg.getJSONObject("owner").string(it) }
                status = if (save) "人物设置已保存" else ""
            } catch (e: Exception) { status = chatError(e) }
            finally { busy = false }
        }
    }
    LaunchedEffect(path) { update(false) }
    ChatCard {
        Text("主人与人物记忆", fontWeight = FontWeight.Bold)
        Text("应用内直接对话默认为主人。QQ 按消息发送者识别，外部聊天不会附带主人资料。", color = chatMuted)
        if (revision != null) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("本地自动总结", Modifier.weight(1f))
                Switch(enabled, { enabled = it; status = "" }, enabled = !busy)
            }
            Text("每日摘要跳过明确的编程、办公请求和 Agent 任务，保留聊天原文。前一天的摘要压缩至约 30%。关闭会清除自动摘要，重开可从历史重建。", color = chatMuted)
            OutlinedTextField(allow, { allow = it; status = "" }, Modifier.fillMaxWidth(), enabled = !busy,
                label = { Text("仅记住这些 QQ 号") }, supportingText = { Text("多个用逗号分隔；留空记住全部。应用主人单独保留。") })
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("暂停全部 QQ 人物记忆与历史召回", Modifier.weight(1f))
                Switch(pauseQQ, { pauseQQ = it; status = "" }, enabled = !busy)
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("名单外的新消息仅用于本轮，不保存对话原文", Modifier.weight(1f))
                Switch(transientQQ, { transientQQ = it; status = "" }, enabled = !busy)
            }
            Text("仅本轮使用文字回复，关闭时名单外仅存档。暂停 QQ 记忆期间，所有 QQ 都按名单外处理。已有存档不会被删除。", color = chatMuted)
            fields.forEach { (key, label) ->
                OutlinedTextField(values[key].orEmpty(), { values[key] = it; status = "" }, Modifier.fillMaxWidth(),
                    enabled = !busy, singleLine = true, label = { Text(label) })
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("主人私聊记忆互通", Modifier.weight(1f))
                Switch(ownerChat, { ownerChat = it; status = "" }, enabled = !busy)
            }
            Text("同一数据库中，应用对话和已绑定的主人 QQ 私聊可互相回忆称呼、回复偏好和相关聊天片段。仅限同一人格版本，群聊不参与。需开启本地自动总结和召回，且主人 QQ 未被暂停或排除。", color = chatMuted)
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("应用内对话时将以上资料发给模型", Modifier.weight(1f))
                Switch(share, { share = it; status = "" }, enabled = !busy)
            }
        }
        if (status.isNotBlank()) Text(status)
        Row {
            FilledTonalButton(onClick = { update(true) }, enabled = !busy && revision != null) { Text("保存人物设置") }
            TextButton(onClick = { update(false) }, enabled = !busy) { Text("重新读取") }
        }
    }
}
