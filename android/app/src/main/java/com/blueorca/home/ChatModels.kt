package com.blueorca.home

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.json.JSONArray
import org.json.JSONObject

private val purposes = listOf(
    "chat" to "聊天", "image" to "绘图", "tts" to "文字转语音", "stt" to "语音转文字",
    "vision" to "视觉识图", "diary" to "日记", "search" to "搜索", "embedding" to "向量",
    "rerank" to "重排", "custom" to "自定义"
)
private val tabs = listOf("library" to "模型库") + purposes
private val modes = listOf("inherit" to "继承全局", "on" to "开启", "off" to "关闭")
private val levels = listOf("" to "默认", "minimal" to "极低", "low" to "低", "medium" to "中", "high" to "高")

@Composable
internal fun ModelCenter(path: String, initialPurpose: String, openConnections: () -> Unit) {
    val scope = rememberCoroutineScope()
    val store = remember(path) { ChatStore(path, scope) }
    val focus = LocalFocusManager.current
    var page by rememberSaveable(initialPurpose) { mutableStateOf(initialPurpose) }
    var providerId by rememberSaveable(path) { mutableStateOf("") }
    var note by remember { mutableStateOf("") }
    val index = tabs.indexOfFirst { it.first == page }.coerceAtLeast(0)
    fun select(next: String) {
        focus.clearFocus()
        note = ""
        store.error = null
        page = next
    }
    fun refresh() {
        note = ""
        store.run { store.reload() }
    }
    LaunchedEffect(store) { refresh() }
    val data = store.snapshot
    Box(Modifier.fillMaxSize().imePadding(), contentAlignment = Alignment.TopCenter) {
        Column(Modifier.widthIn(max = 740.dp).fillMaxSize()) {
            Row(Modifier.fillMaxWidth().padding(start = 16.dp, end = 6.dp, top = 4.dp),
                verticalAlignment = Alignment.CenterVertically) {
                SidebarButton()
                Text("模型配置", Modifier.weight(1f), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
                TextButton(onClick = ::refresh, enabled = !store.busy) { Text("刷新") }
            }
            ScrollableTabRow(selectedTabIndex = index, edgePadding = 0.dp, containerColor = Color.Transparent,
                contentColor = MaterialTheme.colorScheme.primary, divider = { HorizontalDivider(color = Color(0xFFDCE7EC)) }) {
                tabs.forEachIndexed { i, (id, title) ->
                    Tab(selected = index == i, onClick = { select(id) }, enabled = !store.busy,
                        unselectedContentColor = chatMuted, text = {
                            Text(title, maxLines = 1, fontWeight = if (index == i) FontWeight.Bold else FontWeight.Normal)
                        })
                }
            }
            Text("普通聊天默认关闭工具，可在「Linux 运行环境 → 工具桥接」开启白名单工具。请在「Agent 任务」使用网页搜索、图片识别和朗读等工具，在「角色外观」生成设计稿。",
                Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 6.dp),
                color = chatMuted, style = MaterialTheme.typography.bodySmall)
            if (store.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
            val message = store.error ?: note
            if (message.isNotEmpty()) {
                Text(message, Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 6.dp),
                    maxLines = 3, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodySmall,
                    color = if (store.error == null) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.error)
            }
            if (data != null) {
                if (index == 0) ModelLibrary(store, data, openConnections, providerId, { providerId = it }) { note = it }
                else key(page) {
                    ModelScene(store, data, tabs[index], { select("library") }) { note = it }
                }
            } else if (!store.busy && store.error != null) {
                TextButton(onClick = ::refresh, modifier = Modifier.align(Alignment.CenterHorizontally)) { Text("重新读取") }
            }
        }
    }
}

@Composable
private fun ModelLibrary(store: ChatStore, data: ChatSnapshot, openConnections: () -> Unit,
                         providerId: String, selectProvider: (String) -> Unit, notify: (String) -> Unit) {
    val providers = data.providers.filter { it.enabled }
    val provider = providers.find { it.id == providerId } ?: providers.firstOrNull()
    val local = provider != null && isLocalGateway(provider.baseUrl)
    val enabled = !store.busy
    var input by rememberSaveable(provider?.id) { mutableStateOf("") }
    var remote by remember(provider?.id, provider?.revision) { mutableStateOf<List<String>?>(null) }
    var editing by remember { mutableStateOf<ChatModel?>(null) }
    var compatibility by remember { mutableStateOf<ReasoningOptions?>(null) }
    var deleting by remember { mutableStateOf<ChatModel?>(null) }
    var probe by remember { mutableStateOf<Pair<String, String>?>(null) }
    var sample by remember { mutableStateOf<String?>(null) }
    val name = input.trim()
    val matches = remember(remote, name) { remote.orEmpty().filter { it.contains(name, ignoreCase = true) } }
    val alreadySaved = data.models.any { it.provider == provider?.id && it.name == name }
    val focus = LocalFocusManager.current
    fun clearNotice() { store.error = null; notify("") }
    fun switchConnection(id: String) {
        focus.clearFocus()
        input = ""
        remote = null
        clearNotice()
        selectProvider(id)
    }
    fun add(providerId: String) {
        focus.clearFocus()
        clearNotice()
        store.save(chatRequest("put_model", "provider_id" to providerId, "name" to name)) { result ->
            input = ""
            remote = null
            val id = JSONObject(result).getString("id")
            editing = store.snapshot?.models?.find { it.id == id }
            notify("已加入模型库。到上方场景页选择使用它的场景。")
        }
    }
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(12.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        item("connections") {
            Surface(color = MaterialTheme.colorScheme.primaryContainer, shape = RoundedCornerShape(18.dp)) {
                Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text("API 连接", style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold)
                    Text(when {
                        data.providers.isEmpty() -> "先添加服务地址和密钥，再读取模型列表或手动输入模型 ID。"
                        providers.isEmpty() -> "连接已全部停用，请先启用一个连接。"
                        else -> "${providers.size} 个已启用 · ${data.providers.size - providers.size} 个已停用"
                    }, style = MaterialTheme.typography.bodyMedium, color = chatMuted)
                    QuickAiImport(store, notify, ::switchConnection)
                    Button(onClick = openConnections, enabled = enabled, modifier = Modifier.fillMaxWidth()) {
                        Text(if (data.providers.isEmpty()) "添加 API 连接" else "管理 API 连接")
                    }
                }
            }
        }
        if (provider != null) item("add") {
            ChatCard {
                Text("添加模型", style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold)
                ChatChoice("连接", provider.id, providers.map {
                    it.id to if (isLocalGateway(it.baseUrl) && !it.hasKey) "${it.name}（无密钥）" else it.name
                }, enabled, ::switchConnection)
                if (local && !provider.hasKey) {
                    Text("此连接没有调用密钥。使用 WorkBuddy 时，请先从同机反代导出 WorkBuddy-AI.json，再点上方「快捷导入 AI 配置」。",
                        style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
                }
                OutlinedTextField(input, { input = it; clearNotice() }, Modifier.fillMaxWidth(), enabled = enabled,
                    singleLine = true, label = { Text("模型名称或 ID") }, isError = name.length > 256,
                    placeholder = { Text("手动输入或筛选列表") })
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                    TextButton(enabled = enabled, onClick = {
                        focus.clearFocus()
                        clearNotice()
                        remote = null
                        store.run {
                            val raw = orcaCall(store.path, chatRequest("remote_models", "provider_id" to provider.id))
                            val array = JSONArray(raw)
                            remote = List(array.length()) { array.getString(it) }.distinct()
                        }
                    }) { Text("读取模型列表") }
                    TextButton(onClick = { probe = provider.id to name }, enabled = enabled && name.length in 1..256) { Text("测试模型") }
                }
                if (remote != null) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(when {
                            remote.isNullOrEmpty() && local -> "反代返回空列表，请在反代中检查 WorkBuddy 授权和可用模型。"
                            remote.isNullOrEmpty() -> "服务返回空列表，可手动添加。"
                            matches.isEmpty() -> "已读取 ${remote.orEmpty().size} 项，当前筛选无匹配。"
                            else -> "匹配 ${matches.size} 项，点选后添加"
                        },
                            Modifier.weight(1f), color = chatMuted, style = MaterialTheme.typography.bodySmall)
                        if (input.isNotEmpty()) TextButton(onClick = { input = "" }) { Text("清除筛选") }
                        TextButton(onClick = { remote = null }) { Text("收起") }
                    }
                    if (matches.isNotEmpty()) LazyColumn(Modifier.fillMaxWidth().heightIn(max = 200.dp)) {
                        items(matches, key = { it }) { choice ->
                            TextButton(enabled = enabled, onClick = { input = choice; remote = null; clearNotice() }) {
                                Text(choice, Modifier.fillMaxWidth())
                            }
                        }
                    }
                }
                if (name.length > 256) Text("模型 ID 最多 256 个字符", color = MaterialTheme.colorScheme.error)
                Button(onClick = { add(provider.id) }, enabled = enabled && name.length in 1..256 && !alreadySaved,
                    modifier = Modifier.fillMaxWidth()) { Text(if (alreadySaved) "已在模型库中" else "添加到模型库") }
            }
        }
        if (data.models.isNotEmpty()) item("heading") {
            Text("可用模型  ·  ${data.models.size}", Modifier.padding(start = 4.dp), fontWeight = FontWeight.Bold)
        }
        items(data.models, key = { "model:${it.id}" }) { entry ->
            val use = purposes.filter { entry.id in data.route(it.first) }.joinToString("、") { it.second }
            ChatCard {
                Text(entry.name, fontWeight = FontWeight.Bold, maxLines = 3, overflow = TextOverflow.Ellipsis)
                Text(data.providerName(entry.provider), color = chatMuted, style = MaterialTheme.typography.bodySmall)
                Text(profileLabel(entry), style = MaterialTheme.typography.bodyMedium)
                Text(use.ifEmpty { "尚未绑定场景" }, color = MaterialTheme.colorScheme.primary, style = MaterialTheme.typography.labelMedium)
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                    FilledTonalButton(onClick = { clearNotice(); editing = entry }, enabled = enabled) { Text("模型参数") }
                    Box {
                        var menu by remember { mutableStateOf(false) }
                        TextButton(onClick = { menu = true }, enabled = enabled) { Text("更多") }
                        DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                            DropdownMenuItem(text = { Text("思考兼容") }, onClick = {
                                menu = false
                                clearNotice()
                                store.run { compatibility = ReasoningOptions.load(store.path, entry) }
                            })
                            DropdownMenuItem(text = { Text("测试模型") }, onClick = { menu = false; probe = entry.provider to entry.name })
                            DropdownMenuItem(text = { Text("删除模型", color = MaterialTheme.colorScheme.error) },
                                onClick = { menu = false; deleting = entry })
                        }
                    }
                }
            }
        }
    }
    editing?.let { model ->
        ModelProfileEditor(store, model, data.providerName(model.provider), { editing = null }) {
            editing = null
            notify("已保存 ${model.name} 的参数。")
        }
    }
    compatibility?.let { options ->
        ReasoningEditor(store, options, dismiss = { compatibility = null }) {
            compatibility = null
            notify("已更新 ${options.model.name} 的思考兼容设置。")
        }
    }
    probe?.let { (id, model) ->
        val boundToSpeech = data.models.any { it.provider == id && it.name == model && it.id in data.route("tts") }
        val speechHint = boundToSpeech || Regex("""(^|[-_./])tts($|[-_./])""", RegexOption.IGNORE_CASE).containsMatchIn(model)
        var purpose by remember(id, model) { mutableStateOf(if (speechHint) "tts" else "chat") }
        var voice by remember(id, model) { mutableStateOf("") }
        var format by remember(id, model) { mutableStateOf("wav") }
        val tts = purpose == "tts"
        fun startProbe() {
            probe = null
            clearNotice()
            store.run {
                val request = chatRequest("probe", "provider_id" to id, "name" to model, "purpose" to purpose)
                if (tts) {
                    request.put("voice", voice.trim()).put("format", format)
                    sample = mediaRequest(store.path, request).getString("id")
                    notify("语音合成成功 · $model")
                } else {
                    orcaCall(store.path, request)
                    notify("聊天测试成功 · $model")
                }
            }
        }
        AlertDialog(onDismissRequest = { probe = null }, title = { Text("测试模型") },
            text = {
                Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Text("${data.providerName(id)} · $model")
                    ChatChoice("测试用途", purpose, listOf("chat" to "聊天", "tts" to "文字转语音"), true) { purpose = it }
                    if (tts) {
                        OutlinedTextField(voice, { voice = it.take(128) }, Modifier.fillMaxWidth(), singleLine = true,
                            label = { Text("音色（留空自动）") })
                        ChatChoice("音频格式", format, listOf("wav" to "WAV", "mp3" to "MP3", "ogg" to "OGG"), true) { format = it }
                        Text("将合成「你好，这是语音测试。」并保存到媒体库，可能消耗额度。")
                    } else Text("将发送一条简短的聊天请求，可能消耗额度。仅适用于聊天模型。")
                }
            },
            dismissButton = { TextButton(onClick = { probe = null }) { Text("取消") } },
            confirmButton = { TextButton(onClick = ::startProbe, enabled = enabled) { Text(if (tts) "合成试听" else "测试聊天") } })
    }
    sample?.let { mediaId ->
        AlertDialog(onDismissRequest = { sample = null }, title = { Text("语音合成成功") },
            text = { MediaPreview(store.path, mediaId) },
            confirmButton = { TextButton(onClick = { sample = null }) { Text("完成") } })
    }
    deleting?.let { row ->
        ChatConfirm("删除模型？", "将移除 ${data.providerName(row.provider)} 下的 ${row.name}、独立参数及关联的场景绑定。",
            "确认删除", { deleting = null }) {
            deleting = null
            clearNotice()
            store.save(chatRequest("delete_model", "id" to row.id)) { notify("已删除 ${row.name}。") }
        }
    }
}

@Composable
private fun ModelScene(store: ChatStore, data: ChatSnapshot, scene: Pair<String, String>, library: () -> Unit, notify: (String) -> Unit) {
    val (purpose, title) = scene
    val bound = data.bound(purpose)
    val route = data.route(purpose)
    val prefs = androidx.compose.ui.platform.LocalContext.current.livePrefs()
    var speech by remember(prefs) { mutableStateOf(SpeechMode.read(prefs)) }
    val showBindings = purpose != "stt" || speech == SpeechMode.Online
    fun save(ids: List<String>) {
        if (ids.size > 32) { notify("每个场景最多选择 32 个模型"); return }
        store.save(chatRequest("bind", "purpose" to purpose, "model_ids" to JSONArray(ids))) {
            notify("已保存" + title + "模型顺序。")
        }
    }
    fun move(from: Int, to: Int) = save(route.toMutableList().apply { add(to, removeAt(from)) })
    val enabled = !store.busy
    val hint = when (purpose) {
        "chat" -> "用于纯文字聊天。带图消息在「视觉识图」中单独配置。"
        "image" -> "用于 Agent 绘图工具，请选择支持图像生成的模型。"
        "tts" -> "语音对话、自由语音和朗读工具使用此处绑定的模型。语音对话仅在未绑定时使用系统朗读。"
        "stt" -> when (speech) {
            SpeechMode.Local -> "单次语音和自由语音均在手机上识别普通话，无需绑定 API。录音不上传，识别后的文字发给当前会话。"
            SpeechMode.Online -> "单次语音和自由语音都会将录音发送到下方选定的在线转写模型。请选择支持 audio/transcriptions 的模型。"
            SpeechMode.System -> "单次语音使用系统识别，是否联网由系统决定。自由语音和开启悬浮球降噪的单次语音使用本地中文识别。"
        }
        "vision" -> "用于带图聊天、图片识别和识图工具。"
        "diary" -> "用于整理会话历史，不会改变聊天模型。"
        else -> "仅保存此场景的模型选择，不会启用额外服务。"
    }
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(12.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        item {
            ChatCard {
                Text("${title}模型", style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold)
                if (purpose == "stt") {
                    ChatChoice("识别方式", speech.name, SpeechMode.entries.map { it.name to it.title }, enabled) {
                        speech = SpeechMode.valueOf(it)
                        prefs.edit().putString("speech_mode", it).remove("system_speech").apply()
                    }
                    if (showBindings && route.isNotEmpty()) TextButton(onClick = { save(emptyList()) }, enabled = enabled) { Text("清除在线绑定") }
                }
                Text(hint, color = chatMuted, style = MaterialTheme.typography.bodyMedium)
                if (!showBindings) return@ChatCard
                Text("可多选，排在前面的优先使用。聊天和日记遇到连接失败或限流时可切换备用模型。", color = chatMuted)
                if (bound == null) Text(when {
                    data.configured(purpose) -> "已绑定的连接均已停用。"
                    purpose == "tts" -> "未绑定，语音对话将使用手机系统朗读。"
                    purpose == "stt" && data.providers.count { it.enabled } == 1 -> "默认：gpt-4o-transcribe · ${data.providers.first { it.enabled }.name}"
                    purpose == "stt" -> "请添加一个 API 连接；有多个连接时请明确选择转写模型。"
                    data.models.isEmpty() -> "还没有可用模型。"
                    data.models.size == 1 && purpose in setOf("chat", "vision", "image", "diary") -> "未绑定，调用时会使用唯一可用的模型。"
                    else -> "未绑定，请从下方选择。"
                }, style = MaterialTheme.typography.bodySmall)
                TextButton(onClick = library, enabled = enabled) { Text("前往模型库") }
            }
        }
        if (showBindings) items(data.models.sortedBy { route.indexOf(it.id).let { i -> if (i < 0) Int.MAX_VALUE else i } }, key = { it.id }) { model ->
            val rank = route.indexOf(model.id)
            val selected = rank >= 0
            Surface(onClick = {
                save(if (selected) route - model.id else route + model.id)
            }, enabled = enabled, color = if (selected) MaterialTheme.colorScheme.primaryContainer else Color.White,
                shape = RoundedCornerShape(16.dp), border = if (selected) BorderStroke(1.dp, MaterialTheme.colorScheme.primary) else null) {
                Row(Modifier.fillMaxWidth().padding(12.dp), verticalAlignment = Alignment.CenterVertically) {
                    Checkbox(checked = selected, enabled = enabled, onCheckedChange = null)
                    Column(Modifier.weight(1f).padding(start = 12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text(model.name, fontWeight = FontWeight.SemiBold)
                        Text(data.providerName(model.provider) + if (selected) " · 优先级 ${rank + 1}" else "", color = chatMuted,
                            style = MaterialTheme.typography.bodySmall)
                        if (selected && route.size > 1) Row {
                            TextButton(onClick = { move(rank, rank - 1) }, enabled = enabled && rank > 0) { Text("上移") }
                            TextButton(onClick = { move(rank, rank + 1) }, enabled = enabled && rank < route.lastIndex) { Text("下移") }
                        }
                    }
                }
            }
        }
    }
}

private fun profileLabel(model: ChatModel): String {
    val context = model.contextTokens?.let { "$it Token" } ?: "默认上下文"
    val effort = levels.find { it.first == model.effort }?.second
    val thinking = when (model.thinking) { true -> "开启思考"; false -> "关闭思考"; null -> "思考随全局" }
    return "$context · $thinking" + if (model.thinking != false && model.effort.isNotEmpty()) " · $effort" else ""
}

@Composable
private fun ModelProfileEditor(store: ChatStore, model: ChatModel, provider: String, dismiss: () -> Unit, saved: () -> Unit) {
    var context by remember(model) { mutableStateOf(model.contextTokens?.toString().orEmpty()) }
    var mode by remember(model) { mutableStateOf(when (model.thinking) { true -> "on"; false -> "off"; null -> "inherit" }) }
    var level by remember(model) { mutableStateOf(model.effort) }
    val tokens = context.trim().toIntOrNull()
    val valid = context.isBlank() || (tokens != null && tokens in 1024..2097152)
    val enabled = !store.busy
    fun cancel() { if (enabled) dismiss() }
    AlertDialog(onDismissRequest = ::cancel, title = { Text("模型参数") }, text = {
        Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text(model.name, fontWeight = FontWeight.Bold)
            Text("$provider · 所有使用此模型的场景共享参数。", color = chatMuted)
            OutlinedTextField(context, { context = it }, Modifier.fillMaxWidth(), enabled = enabled, isError = !valid,
                singleLine = true, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                label = { Text("上下文长度（Token）") }, supportingText = { Text("1024～2097152，留空继承全局") })
            ChatChoice("思考模式", mode, modes, enabled) { mode = it }
            ChatChoice("思考等级", level, levels, enabled && mode != "off") { level = it }
            Text(if (mode == "off") "已关闭思考，保存时将清除等级。" else "等级设为默认时不发送等级参数。请按服务商支持情况选择。",
                color = chatMuted, style = MaterialTheme.typography.bodySmall)
            TextButton(onClick = { context = ""; mode = "inherit"; level = "" }, enabled = enabled) { Text("恢复默认值") }
            store.error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        }
    }, dismissButton = { TextButton(onClick = ::cancel, enabled = enabled) { Text("取消") } }, confirmButton = {
        TextButton(enabled = enabled && valid, onClick = {
            val profile = JSONObject().apply {
                tokens?.let { put("context_tokens", it) }
                if (mode != "inherit") put("thinking", mode == "on")
                if (mode != "off" && level.isNotEmpty()) put("reasoning_effort", level)
            }
            store.save(chatRequest("model_profile", "model_id" to model.id, "expected_revision" to model.profileRevision,
                "profile" to profile)) { saved() }
        }) { Text(if (enabled) "保存" else "保存中…") }
    })
}
