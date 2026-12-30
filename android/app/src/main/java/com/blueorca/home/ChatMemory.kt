package com.blueorca.home

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject

private data class ChatFact(val id: String, val text: String, val shared: Boolean, val revision: Long)
private data class FactRevision(val revision: Long, val text: String, val time: String)
private data class FactVersions(val current: ChatFact, val previous: List<FactRevision>)
private fun String.characters() = codePointCount(0, length)

private const val PAGE_SIZE = 20
private const val MAX_SEARCH_OFFSET = 10_000
private data class MessagePreview(
    val seq: Long, val id: String, val author: String, val time: String, val text: String, val pinned: Boolean
)
private data class MessagePage(
    val rows: List<MessagePreview>,
    val offset: Int,
    val more: Boolean,
    // Each history page has an exclusive upper bound. Gaps can occur in isolated sessions.
    val historyBounds: List<Long?> = emptyList()
)

private data class MessageSource(val seqs: List<Long>, val messageId: String? = null)

private fun JSONObject.author() = if (string("role") == "user") "我" else string("persona_name").ifBlank { "助手" }

@Composable
private fun SourceDialog(store: ChatStore, session: ChatSession, source: MessageSource, dismiss: () -> Unit) {
    var index by remember(source) { mutableIntStateOf(0) }
    val seq = source.seqs[index]
    var message by remember(source, index) { mutableStateOf<JSONObject?>(null) }
    var error by remember(source, index) { mutableStateOf<String?>(null) }
    var retry by remember { mutableIntStateOf(0) }
    LaunchedEffect(source, index, retry) {
        error = null
        try {
            // The nearest earlier row may be unrelated if this message is no longer visible.
            val raw = orcaCall(store.path, chatRequest("history", "session_id" to session.id,
                "before" to if (seq == Long.MAX_VALUE) seq else seq + 1, "limit" to 1))
            val row = withContext(Dispatchers.Default) { JSONArray(raw).optJSONObject(0) }
            if (row == null || row.getLong("seq") != seq ||
                (source.messageId != null && row.string("id") != source.messageId)) {
                error = "这条消息已不存在或不可见。"
            } else message = row
        } catch (e: Exception) { error = chatError(e) }
    }
    AlertDialog(onDismissRequest = dismiss, title = {
        Text(if (source.messageId == null) "日记来源 · ${index + 1} / ${source.seqs.size}" else "消息原文")
    }, text = {
        key(index) {
            Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("${session.title} · #$seq", color = chatMuted)
                val row = message
                when {
                    row != null -> {
                        Text("${row.author()} · ${row.string("ts")}", style = MaterialTheme.typography.bodySmall)
                        SelectionContainer { Text(row.string("text")) }
                        SelectionContainer { Text("消息 ID ${row.string("id")}", color = chatMuted,
                            style = MaterialTheme.typography.bodySmall) }
                    }
                    error != null -> {
                        Text(error.orEmpty(), color = MaterialTheme.colorScheme.error)
                        TextButton(onClick = { retry++ }) { Text("重新读取") }
                    }
                    else -> LinearProgressIndicator(Modifier.fillMaxWidth())
                }
            }
        }
    }, dismissButton = {
        if (source.seqs.size > 1) Row {
            TextButton(onClick = { if (index > 0) index-- }, enabled = index > 0) { Text("上一条") }
            TextButton(onClick = { if (index < source.seqs.lastIndex) index++ }, enabled = index < source.seqs.lastIndex) { Text("下一条") }
        }
    }, confirmButton = { TextButton(onClick = dismiss) { Text("关闭") } })
}

@Composable
internal fun ChatMemory(store: ChatStore, session: ChatSession, openPersona: () -> Unit, openSettings: () -> Unit) {
    var tab by remember { mutableIntStateOf(0) }
    var facts by remember { mutableStateOf(emptyList<ChatFact>()) }
    var edit by remember { mutableStateOf<ChatFact?>(null) }
    var deleting by remember { mutableStateOf<ChatFact?>(null) }
    var versions by remember { mutableStateOf<FactVersions?>(null) }
    var query by remember { mutableStateOf("") }
    var results by remember { mutableStateOf<MessagePage?>(null) }
    var source by remember { mutableStateOf<MessageSource?>(null) }
    val messagesList = rememberLazyListState()
    var tools by remember { mutableStateOf(emptyList<JSONObject>()) }
    var daily by remember { mutableStateOf(emptyList<JSONObject>()) }
    var diaries by remember { mutableStateOf(emptyList<JSONObject>()) }
    var confirmDiary by remember { mutableStateOf(false) }
    var diaryNote by remember { mutableStateOf("") }
    val enabled = !store.busy
    fun request(op: String, vararg args: Pair<String, Any?>) = chatRequest(op, "session_id" to session.id, *args)
    suspend fun readFacts() {
        facts = JSONArray(orcaCall(store.path, request("facts"))).rows {
            ChatFact(it.getString("id"), it.getString("text"), it.flag("shared"), it.getLong("revision"))
        }
    }
    suspend fun readDiaries() {
        daily = JSONArray(orcaCall(store.path, request("daily_memories"))).rows { it }
        diaries = JSONArray(orcaCall(store.path, request("diaries"))).rows { it }.asReversed()
    }
    suspend fun loadMessages(offset: Int = 0, bounds: List<Long?> = listOf(null)) {
        val keyword = query.trim()
        val history = keyword.isEmpty()
        val req = if (history) request("history", "before" to bounds.last(), "limit" to PAGE_SIZE + 1)
            else request("search", "query" to keyword, "limit" to PAGE_SIZE + 1, "offset" to offset)
        val raw = orcaCall(store.path, req)
        val page = withContext(Dispatchers.Default) {
            val rows = JSONArray(raw).rows { row ->
                val text = row.string("text")
                val preview = if (text.length <= 480) text else text.take(480).dropLastWhile { it.isHighSurrogate() } + "…"
                MessagePreview(row.getLong("seq"), row.getString("id"), row.author(), row.string("ts"), preview, row.flag("pinned"))
            }
            val ordered = if (history) rows.asReversed() else rows
            MessagePage(ordered.take(PAGE_SIZE), offset, rows.size > PAGE_SIZE,
                if (history) bounds else emptyList())
        }
        // The core may stop a history response early at its byte limit.
        val oldest = page.rows.lastOrNull()?.seq ?: 0L
        results = if (history && !page.more && oldest > 1L) {
            val earlier = orcaCall(store.path, request("history", "before" to oldest, "limit" to 1))
            page.copy(more = withContext(Dispatchers.Default) { JSONArray(earlier).length() > 0 })
        } else page
        messagesList.scrollToItem(0)
    }
    fun refresh() {
        diaryNote = ""
        store.run {
            when (tab) {
                0 -> readFacts()
                2 -> tools = JSONArray(orcaCall(store.path, request("tool_history"))).rows { it }
                3 -> readDiaries()
            }
        }
    }
    LaunchedEffect(tab) { refresh() }
    fun cancel() { if (enabled) { edit = null; store.error = null } }
    BackHandler(edit != null, ::cancel)
    val used = facts.filterNot { it.shared }.sumOf { it.text.characters() }
    fun closeVersions() { if (enabled) { versions = null; store.error = null } }
    BackHandler(versions != null, ::closeVersions)
    versions?.let { history ->
        val fact = history.current
        var restoring by remember(history) { mutableStateOf<FactRevision?>(null) }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("记忆版本", Modifier.weight(1f), fontWeight = FontWeight.Bold)
            TextButton(onClick = ::closeVersions, enabled = enabled) { Text("返回记忆列表") }
        }
        LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp)) {
            item {
                ChatCard {
                    Text("当前版本 ${fact.revision} · " + if (fact.shared) "所有会话共享" else "仅此会话",
                        fontWeight = FontWeight.Bold)
                    SelectionContainer { Text(fact.text) }
                }
            }
            item { Text(if (history.previous.isEmpty()) "还没有历史版本。" else "保留最近 20 个历史版本。", color = chatMuted) }
            items(history.previous, key = { it.revision }) { version ->
                val total = used - fact.text.characters() + version.text.characters()
                val exceeds = !fact.shared && total > 100
                ChatCard {
                    Text("版本 ${version.revision} · ${version.time}", color = chatMuted)
                    SelectionContainer { Text(version.text) }
                    if (exceeds) Text("恢复后独立记忆共 $total 字，超过 100 字上限。", color = MaterialTheme.colorScheme.error)
                    OutlinedButton(onClick = { restoring = version }, enabled = enabled && !exceeds && version.text != fact.text) {
                        Text(if (version.text == fact.text) "与当前内容一致" else "恢复此版本")
                    }
                }
            }
        }
        restoring?.let { version ->
            ChatConfirm("恢复版本 ${version.revision}？", "将以此内容创建新版本，当前内容会保留在版本记录中。" +
                if (fact.shared) "此变更会影响所有会话。" else "", "确认恢复", { restoring = null }) {
                restoring = null
                store.run {
                    orcaCall(store.path, request("put_fact", "id" to fact.id, "revision" to fact.revision,
                        "shared" to fact.shared, "text" to version.text))
                    versions = null
                    readFacts()
                }
            }
        }
        return
    }
    edit?.let { fact ->
        var text by remember { mutableStateOf(fact.text) }
        var shared by remember { mutableStateOf(fact.shared) }
        val total = used - (if (fact.shared) 0 else fact.text.characters()) + (if (shared) 0 else text.trim().characters())
        Column(Modifier.verticalScroll(rememberScrollState()).padding(vertical = 10.dp)) {
            ChatCard {
                Text(if (fact.id.isEmpty()) "添加记忆" else "编辑记忆", fontWeight = FontWeight.Bold)
                OutlinedTextField(text, { text = it }, Modifier.fillMaxWidth(), enabled = enabled, minLines = 3,
                    maxLines = 8, label = { Text("记忆内容") })
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("所有会话共享", Modifier.weight(1f))
                    Switch(shared, { shared = it }, enabled = enabled && fact.id.isEmpty())
                }
                if (shared) Text("共享记忆也会提供给其他会话。", color = chatMuted)
                else Text("本会话独立记忆合计 $total / 100 字", color = if (total > 100) MaterialTheme.colorScheme.error else chatMuted)
                ChatSave(enabled, text.isNotBlank() && (shared || total <= 100), ::cancel) {
                    store.run {
                        orcaCall(store.path, request("put_fact", "text" to text.trim(), "shared" to shared,
                            "id" to fact.id.ifEmpty { null }, "revision" to fact.revision.takeIf { fact.id.isNotEmpty() }))
                        edit = null
                        readFacts()
                    }
                }
            }
        }
        return
    }
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text("L0 人设", Modifier.weight(1f), fontWeight = FontWeight.Bold)
        TextButton(onClick = openPersona, enabled = enabled) { Text("管理人格") }
        TextButton(onClick = openSettings, enabled = enabled) { Text("召回设置") }
    }
    ChatTabs(listOf("识海", "会话", "工具记录", "日记"), tab, enabled) { tab = it; store.error = null }
    val description = when (tab) {
        0 -> "L1 识海：保存偏好和约定，聊天时按相关性召回。"
        1 -> "L3 会话：查看或搜索聊天原文。自动摘要过滤不会删掉消息。"
        3 -> "L2 日记：每日摘要跳过明确的编程、办公请求和 Agent 任务；日记另由模型整理。"
        else -> null
    }
    description?.let { Text(it, color = chatMuted, style = MaterialTheme.typography.bodySmall) }
    key(tab) {
        val listState = if (tab == 1) messagesList else rememberLazyListState()
        LazyColumn(Modifier.fillMaxSize(), state = listState, contentPadding = PaddingValues(vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp)) {
            item {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(session.title, Modifier.weight(1f), fontWeight = FontWeight.Bold)
                    if (tab != 1) TextButton(onClick = ::refresh, enabled = enabled) { Text("重新读取") }
                }
            }
            when (tab) {
                0 -> {
                    item {
                        Text("本会话独立记忆 $used / 100 字", color = chatMuted)
                        Button(onClick = { edit = ChatFact("", "", false, 0) }, enabled = enabled,
                            modifier = Modifier.fillMaxWidth()) { Text("添加记忆") }
                        if (enabled && facts.isEmpty()) Text("还没有记忆。", color = chatMuted)
                    }
                    items(facts, key = { it.id }) { fact ->
                        ChatCard {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                Text(if (fact.shared) "所有会话共享" else "仅此会话", Modifier.weight(1f), color = chatMuted)
                                TextButton(onClick = { edit = fact }, enabled = enabled) { Text("编辑") }
                                TextButton(onClick = { deleting = fact }, enabled = enabled) {
                                    Text("删除", color = MaterialTheme.colorScheme.error)
                                }
                            }
                            SelectionContainer { Text(fact.text) }
                            TextButton(onClick = {
                                store.run {
                                    val raw = orcaCall(store.path, request("fact_history", "id" to fact.id))
                                    val previous = withContext(Dispatchers.Default) {
                                        JSONArray(raw).rows { FactRevision(it.getLong("revision"), it.getString("text"), it.string("updated_at")) }
                                    }
                                    versions = FactVersions(fact, previous)
                                }
                            }, enabled = enabled) { Text("版本记录 · 当前版本 ${fact.revision}") }
                        }
                    }
                }
                1 -> {
                    item {
                        OutlinedTextField(query, { query = it; results = null }, Modifier.fillMaxWidth(), enabled = enabled,
                            singleLine = true, label = { Text(if (session.isolated) "搜索当前人格消息" else "搜索本会话消息") })
                        Button(onClick = { store.run { loadMessages() } }, enabled = enabled,
                            modifier = Modifier.fillMaxWidth()) { Text(if (query.isBlank()) "浏览历史消息" else "搜索") }
                        Text("留空可浏览历史。置顶可避免旧消息随时间降低检索权重。", color = chatMuted,
                            style = MaterialTheme.typography.bodySmall)
                    }
                    results?.let { page ->
                        val history = page.historyBounds.isNotEmpty()
                        val pageNumber = if (history) page.historyBounds.size else page.offset / PAGE_SIZE + 1
                        val capped = !history && page.offset + PAGE_SIZE > MAX_SEARCH_OFFSET
                        item {
                            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.SpaceBetween) {
                                TextButton(onClick = {
                                    store.run {
                                        if (history) loadMessages(bounds = page.historyBounds.dropLast(1))
                                        else loadMessages(page.offset - PAGE_SIZE)
                                    }
                                }, enabled = enabled && pageNumber > 1) { Text("上一页") }
                                Text("第 $pageNumber 页", color = chatMuted)
                                TextButton(onClick = {
                                    store.run {
                                        if (history) loadMessages(bounds = page.historyBounds + page.rows.last().seq)
                                        else loadMessages(page.offset + PAGE_SIZE)
                                    }
                                }, enabled = enabled && page.more && !capped) { Text("下一页") }
                            }
                            if (page.rows.isEmpty()) Text(if (history) "没有可见的历史消息。" else "未找到相关消息。", color = chatMuted)
                            if (capped && page.more) Text("已达到翻页上限，请缩小搜索范围。", color = chatMuted)
                        }
                        items(page.rows, key = { it.seq }) { row ->
                            val seq = row.seq
                            val pinned = row.pinned
                            ChatCard {
                                Text("#$seq · ${row.author} · ${row.time}", color = chatMuted,
                                    style = MaterialTheme.typography.labelMedium)
                                SelectionContainer { Text(row.text, maxLines = 6,
                                    overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis) }
                                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                                    TextButton(onClick = { source = MessageSource(listOf(seq), row.id) },
                                        enabled = enabled) { Text("查看原文") }
                                    TextButton(onClick = {
                                        store.run {
                                            orcaCall(store.path, request("pin", "seq" to seq, "pinned" to !pinned))
                                            // Reflect the committed state even if fetching the new ranking fails.
                                            results = page.copy(rows = page.rows.map {
                                                if (it.seq == seq) it.copy(pinned = !pinned) else it
                                            })
                                            if (!history) loadMessages(page.offset)
                                        }
                                    }, enabled = enabled) { Text(if (pinned) "取消置顶" else "置顶") }
                                }
                            }
                        }
                    }
                }
                3 -> {
                    item {
                        Text("仅展示当前人格的日记，最新的排在前面。", color = chatMuted)
                        OutlinedButton(onClick = { confirmDiary = true }, enabled = enabled,
                            modifier = Modifier.fillMaxWidth()) { Text("手动重试整理日记") }
                        if (diaryNote.isNotBlank()) Text(diaryNote, color = MaterialTheme.colorScheme.primary)
                        if (enabled && diaries.isEmpty()) Text("还没有日记。", color = chatMuted)
                    }
                    items(daily) { row ->
                        ChatCard {
                            val who = row.string("person").let { if (it == "app") "应用主人" else "QQ $it" }
                            Text(row.string("date") + " · " + who + if (row.flag("compressed")) " · 已压缩" else " · 当日记忆", color = chatMuted)
                            Text(row.string("body"))
                            val seqs = remember(row) {
                                val ids = row.optJSONArray("seqs") ?: JSONArray()
                                List(ids.length()) { ids.getLong(it) }
                            }
                            if (seqs.isNotEmpty()) OutlinedButton(onClick = { source = MessageSource(seqs) }, enabled = enabled) {
                                Text("查看摘要来源 · 最近 ${seqs.size} 条")
                            }
                        }
                    }
                    items(diaries) { diary ->
                        ChatCard {
                            Text("消息 ${diary.string("first_seq")} 至 ${diary.string("last_seq")}", color = chatMuted,
                                style = MaterialTheme.typography.labelMedium)
                            SelectionContainer { Text(diary.string("body")) }
                            val seqs = remember(diary) {
                                val ids = diary.optJSONArray("seqs") ?: JSONArray()
                                List(ids.length()) { ids.getLong(it) }
                            }
                            if (seqs.isEmpty()) Text("没有可查看的来源消息。", color = chatMuted)
                            else OutlinedButton(onClick = { source = MessageSource(seqs) }, enabled = enabled) {
                                Text("查看来源 · ${seqs.size} 条原文")
                            }
                        }
                    }
                }
                2 -> {
                    if (enabled && tools.isEmpty()) item { Text("当前会话还没有工具调用记录。", color = chatMuted) }
                    items(tools) { tool ->
                        var expanded by remember(tool) { mutableStateOf(false) }
                        ChatCard {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                Text(tool.string("name"), Modifier.weight(1f), fontWeight = FontWeight.Bold)
                                val ok = tool.flag("ok")
                                Text(if (ok) "成功" else "失败", color = if (ok) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.error)
                                TextButton(onClick = { expanded = !expanded }) { Text(if (expanded) "收起" else "详情") }
                            }
                            if (expanded) {
                                val time = tool.optLong("created_at")
                                val date = if (time > 0) java.text.DateFormat.getDateTimeInstance().format(
                                    java.util.Date(if (time < 100000000000L) time * 1000 else time)) else tool.string("created_at")
                                Text(date, color = chatMuted)
                                SelectionContainer { Text("调用编号 ${tool.string("call_id")}\n轮次 ${tool.string("turn_id")}",
                                    style = MaterialTheme.typography.bodySmall) }
                            }
                        }
                    }
                }
            }
        }
    }
    source?.let { SourceDialog(store, session, it) { source = null } }
    if (confirmDiary) ChatConfirm("重试整理日记？", "将使用模型整理符合条件的对话，可能消耗额度。",
        "继续", { confirmDiary = false }) {
        confirmDiary = false
        diaryNote = ""
        store.run {
            val previous = diaries.size
            orcaCall(store.path, request("diary_retry"))
            readDiaries()
            diaryNote = if (diaries.size > previous) "已生成新日记。" else "此次未新增日记。"
        }
    }
    deleting?.let { fact ->
        ChatConfirm("删除记忆？", if (fact.shared) "此条共享记忆将从所有会话移除。" else "此操作无法撤销。",
            "确认删除", { deleting = null }) {
            deleting = null
            store.run {
                orcaCall(store.path, request("delete_fact", "id" to fact.id, "revision" to fact.revision))
                readFacts()
            }
        }
    }
}
