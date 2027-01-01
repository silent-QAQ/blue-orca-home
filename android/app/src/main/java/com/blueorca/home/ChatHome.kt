package com.blueorca.home

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch

internal val chatMuted = Color(0xFF47677B)

@Composable
internal fun ChatHome(
    home: HomeRuntime, page: AppPage, messages: LazyListState, open: (AppPage) -> Unit,
    dataRestored: Boolean, restoreHandled: () -> Unit, openModels: (String) -> Unit
) {
    val path = home.path
    val scope = rememberCoroutineScope()
    val store = remember(path) { ChatStore(path, scope) }
    var selected by remember(home) { mutableStateOf(home.lastSession) }
    fun reload() = store.run { store.reload() }
    LaunchedEffect(store) { reload() }
    val data = store.snapshot
    val current = data?.sessions?.let { rows -> rows.find { it.id == selected } ?: rows.firstOrNull() }
    val thread = home.thread?.takeIf { it.sessionId == current?.id }
    LaunchedEffect(current?.id, current?.persona, current?.isolated, data != null) {
        if (data != null) {
            if (current != null) selected = current.id
            // Ordinary navigation must not reset the loaded history or an in-flight turn.
            home.select(current, dataRestored)
            if (dataRestored) restoreHandled()
            home.completeRecovery()
        }
    }
    Box(Modifier.fillMaxSize().imePadding(), contentAlignment = Alignment.TopCenter) {
        Column(Modifier.widthIn(max = 720.dp).fillMaxSize().padding(horizontal = 12.dp)) {
            Row(Modifier.fillMaxWidth().heightIn(min = 60.dp), verticalAlignment = Alignment.CenterVertically) {
                SidebarButton()
                if (page == AppPage.Chat) {
                    val enabled = data != null && home.thread?.turn == null && !store.busy
                    Column(Modifier.weight(1f).clickable(enabled = enabled) { open(AppPage.Sessions) }
                        .padding(start = 4.dp, top = 8.dp, bottom = 8.dp)) {
                        Text(current?.title ?: "大肥鱼之家", fontWeight = FontWeight.Bold,
                            style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        val persona = data?.personas?.find { it.id == current?.persona }?.name ?: "会话与人格"
                        Text(persona + if (current?.isolated == true) " · 隔离" else "", color = chatMuted,
                            style = MaterialTheme.typography.labelMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                    PhoneControlButton()
                    FilledTonalButton(onClick = { open(AppPage.Sessions) }, enabled = enabled,
                        contentPadding = PaddingValues(horizontal = 16.dp)) { Text("会话") }
                } else {
                    Text(page.title, Modifier.weight(1f), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
                    TextButton(onClick = { open(AppPage.Chat) }, enabled = !store.busy) { Text("返回聊天") }
                }
            }
            if (store.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
            home.notice?.let { text ->
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(text, Modifier.weight(1f), color = chatMuted, style = MaterialTheme.typography.bodySmall)
                    TextButton(onClick = { home.notice = null }) { Text("知道了") }
                }
            }
            store.error?.let { message ->
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(message, Modifier.weight(1f), color = MaterialTheme.colorScheme.error)
                    TextButton(onClick = ::reload) { Text("刷新") }
                }
            }
            if (data != null) when (page) {
                AppPage.Sessions, AppPage.Personas -> ChatSessions(store, data, current?.id, page == AppPage.Personas) {
                    selected = it
                    open(AppPage.Chat)
                }
                AppPage.Memory -> if (current != null) key(current) { ChatMemory(store, current, { open(AppPage.Personas) }, { open(AppPage.Preferences) }) }
                    else Text("请先新建会话。")
                AppPage.Chat -> if (thread == null) {
                    if (home.visible) FishBackground(Modifier.weight(1f).fillMaxWidth(), dimmed = false)
                    Button(onClick = { open(AppPage.Sessions) }, modifier = Modifier.fillMaxWidth()) { Text("新建或恢复会话") }
                } else key(thread) {
                    val purpose = if (thread.images.isEmpty()) "chat" else "vision"
                    Conversation(thread, messages, data.selectedModel(purpose), !store.busy, home.visible) {
                        openModels(if (data.models.isEmpty()) "library" else purpose)
                    }
                }
                else -> Unit
            }
        }
    }
}

@Composable
internal fun ColumnScope.Conversation(
    thread: ChatThread, list: LazyListState, model: ChatModel?, enabled: Boolean, visible: Boolean, models: () -> Unit
) {
    val turn = thread.turn
    val active = turn != null
    val compact = androidx.compose.ui.platform.LocalConfiguration.current.screenHeightDp < 520
    val scene = if (thread.images.isEmpty()) "聊天" else "识图"
    val scope = rememberCoroutineScope()
    val away by remember { derivedStateOf { list.firstVisibleItemIndex > 0 || list.firstVisibleItemScrollOffset > 100 } }
    LaunchedEffect(thread.turn) { if (active) list.scrollToItem(0) }
    if (thread.loading) LinearProgressIndicator(Modifier.fillMaxWidth())
    val welcome = thread.history.isEmpty() && !active && thread.ready
    val context = androidx.compose.ui.platform.LocalContext.current
    val prefs = context.livePrefs()
    BoxWithConstraints(Modifier.weight(1f).fillMaxWidth()
        .then(if (!welcome && visible && !thread.isAgent) Modifier.fishTouch(prefs, requireEnabled = true) else Modifier)
        .background(Brush.radialGradient(listOf(Color(0xFFD9EEEF), Color.Transparent)))) {
        val sideBySide = welcome && maxWidth > maxHeight * 1.35f
        val fishSpace = when {
            !welcome -> Modifier.fillMaxSize()
            sideBySide -> Modifier.fillMaxHeight().fillMaxWidth(.42f).align(Alignment.CenterStart)
            else -> Modifier.fillMaxSize().padding(bottom = minOf(maxHeight * .48f, if (model == null) 146.dp else 90.dp))
        }
        if (visible && !thread.isAgent) FishBackground(fishSpace, dimmed = !welcome)
        if (welcome) {
            val greeting = if (thread.isAgent) Modifier.align(Alignment.Center) else if (sideBySide) Modifier.align(Alignment.CenterEnd).fillMaxWidth(.58f)
                else Modifier.align(Alignment.BottomCenter).heightIn(max = maxHeight * .48f)
            Column(greeting.verticalScroll(rememberScrollState()).padding(vertical = 10.dp),
                horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(if (thread.isAgent) "新任务" else "欢迎回家", style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold)
                Text(if (model == null) "请在模型中心选择${scene}模型。" else if (thread.isAgent) "描述要完成的任务，模型将按权限调用工具。" else "今天想聊些什么？",
                    color = chatMuted, style = MaterialTheme.typography.bodyMedium)
                if (model == null) Button(onClick = models, enabled = enabled) { Text("配置${scene}模型") }
            }
        } else LazyColumn(Modifier.fillMaxSize(), state = list, reverseLayout = true,
            verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.Bottom), contentPadding = PaddingValues(vertical = 12.dp)) {
            if (turn != null) {
                item("candidate:$turn") {
                    ChatBubble(thread, false, thread.answer, thread.thinking, turn, streaming = true)
                }
                item("pending:$turn") {
                    val media = thread.images.joinToString("") { "\n[[img:$it]]" }
                    ChatBubble(thread, true, thread.pending + media, "", turn)
                }
            }
            if (thread.newer && !active) item("newer") {
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.Center) {
                    TextButton(onClick = { thread.load(forward = true) }, enabled = !thread.loading) { Text("查看较新消息") }
                    TextButton(onClick = { thread.load() }, enabled = !thread.loading) { Text("回到最新") }
                }
            }
            items(thread.history.asReversed(), key = { it.seq }) { row ->
                ChatBubble(thread, row.role == "user", row.text, row.reasoning, row.turnId, seq = row.seq)
            }
            if (thread.older) item("older") {
                TextButton(onClick = { thread.load(true); scope.launch { list.scrollToItem(0) } }, Modifier.fillMaxWidth(), enabled = !active && !thread.loading) {
                    Text("加载更早的消息")
                }
            }
        }
        if (visible && !welcome && !thread.isAgent) AvatarChatBubble()
        if (away) FilledTonalButton(enabled = !thread.loading, onClick = { if (thread.newer) thread.load(); scope.launch { list.scrollToItem(0) } },
            modifier = Modifier.align(Alignment.BottomCenter)) { Text("回到最新") }
    }
    if (thread.diaryWarning) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("回复已保存，自动整理日记失败。可在「记忆」的「日记」页重试。",
                Modifier.weight(1f), style = MaterialTheme.typography.bodySmall, color = chatMuted)
            TextButton(onClick = { thread.diaryWarning = false }) { Text("知道了") }
        }
    }
    thread.error?.let { message ->
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(message, Modifier.weight(1f), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
            TextButton(onClick = { if (thread.ready) thread.error = null else thread.load() }) {
                Text(if (thread.ready) "知道了" else "重新读取")
            }
        }
    }
    Surface(color = Color.White, shape = RoundedCornerShape(24.dp), modifier = Modifier.padding(bottom = 8.dp)) {
        Column(Modifier.padding(horizontal = 8.dp, vertical = 4.dp)) {
            if (!active && thread.images.isNotEmpty()) {
                LazyRow(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                    items(thread.images, key = { it }) { id ->
                        Box(Modifier.size(52.dp).padding(2.dp)) { MediaPreview(thread.path, id) }
                        TextButton(onClick = { thread.images = thread.images - id }) { Text("移除") }
                    }
                }
            }
            TextField(thread.draft, { thread.draft = it }, Modifier.fillMaxWidth(), maxLines = if (compact) 1 else 4,
                enabled = !thread.appending && !thread.stopping,
                placeholder = { Text(if (active) "补充本轮消息…" else if (thread.isAgent) "输入任务要求…" else "输入消息…") },
                colors = TextFieldDefaults.colors(focusedContainerColor = Color.Transparent,
                    unfocusedContainerColor = Color.Transparent, focusedIndicatorColor = Color.Transparent,
                    unfocusedIndicatorColor = Color.Transparent))
            Row(verticalAlignment = Alignment.CenterVertically) {
                TextButton(onClick = models, enabled = enabled && !active, modifier = Modifier.weight(1f)) {
                    Text(model?.let { "$scene · ${it.name}" } ?: "选择${scene}模型", maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                if (!active && thread.images.size < 16) MediaPicker(thread.path,
                    onPick = { id -> if (thread.turn == null) thread.images = (thread.images + id).distinct() },
                    onError = { thread.error = it }, sessionId = thread.sessionId)
                if (active) TextButton(onClick = thread::stop, enabled = !thread.stopping) {
                    Text(if (thread.stopping) "停止中" else "停止", color = MaterialTheme.colorScheme.error)
                }
                val open = if (!active && !thread.isAgent && thread.images.isEmpty()) context.launchQuery(thread.draft) else null
                Button(onClick = {
                    if (open==null) thread.submit()
                    else { context.showAppPicker(open); thread.draft="" }
                }, enabled = enabled && thread.ready && !thread.loading && !thread.appending &&
                    !thread.stopping && (active || model != null || open!=null) && thread.draft.isNotBlank()) { Text(if (active) "补充" else if (open!=null) "打开" else "发送") }
            }
        }
    }
}

@Composable
private fun ChatBubble(thread: ChatThread, user: Boolean, text: String, reasoning: String,
                       turnId: String, streaming: Boolean = false, seq: Long? = null) {
    val thoughtKey = if (turnId.isBlank()) "row:$seq" else "turn:$turnId"
    val expanded = thread.openThoughts[thoughtKey] == true
    Box(Modifier.fillMaxWidth(), contentAlignment = if (user) Alignment.TopEnd else Alignment.TopStart) {
        Surface(color = if (user) Color(0xFF005558).copy(alpha = .82f) else Color.White.copy(alpha = .78f),
            contentColor = if (user) Color.White else MaterialTheme.colorScheme.onSurface,
            modifier = if (user) Modifier.padding(start = 30.dp) else Modifier.padding(end = 24.dp),
            shape = RoundedCornerShape(18.dp, 18.dp, if (user) 4.dp else 18.dp, if (user) 18.dp else 4.dp)) {
            Column(Modifier.padding(horizontal = 16.dp, vertical = 12.dp)) {
                if (!user && reasoning.isNotBlank()) {
                    TextButton(onClick = {
                        if (expanded) thread.openThoughts.remove(thoughtKey)
                        else thread.openThoughts[thoughtKey] = true
                    }) {
                        Text(if (expanded) "收起思考" else if (streaming && text.isBlank()) "正在思考 · 展开" else "查看思考")
                    }
                    if (expanded) ChatPlainText(reasoning, muted = true)
                }
                if (streaming && text.isBlank() && reasoning.isBlank()) Text("正在等待回复…", color = chatMuted)
                if (text.isNotBlank()) {
                    // Partial model output has not yet passed the core's media checks.
                    if (streaming) ChatPlainText(text) else ChatContent(thread.path, text)
                }
                if (!user) thread.toolSummaries[turnId]?.let { summary ->
                    HorizontalDivider(Modifier.padding(vertical = 8.dp))
                    Text("工具记录 · $summary", color = chatMuted, style = MaterialTheme.typography.bodySmall)
                }
            }
        }
    }
}

@Composable
internal fun ChatCard(content: @Composable ColumnScope.() -> Unit) {
    Surface(color = Color.White, shape = RoundedCornerShape(20.dp), modifier = Modifier.fillMaxWidth()) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp), content = content)
    }
}

@Composable
internal fun ChatConfirm(title: String, detail: String, action: String, cancel: () -> Unit, confirm: () -> Unit) {
    AlertDialog(onDismissRequest = cancel, title = { Text(title) },
        text = { Text(detail, Modifier.verticalScroll(rememberScrollState())) },
        dismissButton = { TextButton(onClick = cancel) { Text("取消") } },
        confirmButton = { TextButton(onClick = confirm) { Text(action) } })
}

@Composable
internal fun ChatChoice(label: String, value: String, choices: List<Pair<String, String>>, enabled: Boolean,
                        choose: (String) -> Unit) {
    var expanded by remember { mutableStateOf(false) }
    Box {
        OutlinedButton(onClick = { expanded = true }, modifier = Modifier.fillMaxWidth(), enabled = enabled && choices.isNotEmpty()) {
            Text("$label · ${choices.find { it.first == value }?.second ?: "请选择"}", Modifier.weight(1f),
                maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text("切换")
        }
        DropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }, modifier = Modifier.heightIn(max = 320.dp)) {
            for ((id, name) in choices) DropdownMenuItem(text = { Text(name) }, onClick = {
                expanded = false
                choose(id)
            })
        }
    }
}
