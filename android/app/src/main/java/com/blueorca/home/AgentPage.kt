package com.blueorca.home

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.ui.platform.LocalContext
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import java.time.LocalDateTime
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.DateTimeParseException
import java.time.format.ResolverStyle
import java.util.Locale

private val planDateFormat = DateTimeFormatter.ofPattern("uuuu-MM-dd HH:mm", Locale.ROOT)
    .withResolverStyle(ResolverStyle.STRICT)

private fun planFirstRun(input: String, interval: Long): Pair<String, Long> {
    val value = input.trim()
    if (value.isEmpty()) return "delay" to interval
    if (value.all { it in '0'..'9' }) {
        val delay = value.toLongOrNull()
        require(delay != null && delay in 0L..525600L) { "首次等待应为 0 至 525600 分钟" }
        return "delay" to delay
    }
    require(Regex("[1-9][0-9]{3}-[0-9]{2}-[0-9]{2} [0-9]{2}:[0-9]{2}").matches(value)) {
        "请输入等待分钟，或使用 YYYY-MM-DD HH:mm 格式"
    }
    val date = try { LocalDateTime.parse(value, planDateFormat) }
    catch (_: DateTimeParseException) { throw IllegalArgumentException("日期或时间无效") }
    val offsets = ZoneId.systemDefault().rules.getValidOffsets(date)
    require(offsets.isNotEmpty()) { "该时间在本地时区不存在" }
    require(offsets.size == 1) { "该时间在本地时区出现两次，请换一个时间" }
    return "first_at" to date.toEpochSecond(offsets.single())
}

@Composable
internal fun AgentPage(home: HomeRuntime, open: (AppPage) -> Unit) {
    val scope = rememberCoroutineScope()
    val store = remember(home) { ChatStore(home.path, scope) }
    val thread = home.agentThread
    val data = store.snapshot
    val enabled = !store.busy && thread?.turn == null
    var permission by remember { mutableStateOf("") }
    var creating by remember { mutableStateOf(false) }
    var scheduling by remember { mutableStateOf(false) }
    var title by remember { mutableStateOf("") }
    var planTask by remember { mutableStateOf("") }
    var planFirst by remember { mutableStateOf("") }
    var planMinutes by remember { mutableStateOf("1440") }
    var daily by remember { mutableStateOf(false) }
    var dailyTime by remember { mutableStateOf("09:00") }
    var dailyZone by remember { mutableStateOf(ZoneId.systemDefault().id) }
    val planSid = thread?.sessionId
    var plans by remember(planSid) { mutableStateOf(emptyList<JSONObject>()) }
    var shareChoice by remember(planSid) { mutableStateOf<Boolean?>(null) }
    var deleting by remember(planSid) { mutableStateOf<JSONObject?>(null) }
    suspend fun readPlans(sid: String) {
        plans = JSONArray(orcaCall(home.path, chatRequest("plans", "session_id" to sid))).rows { it }
    }
    fun changePlan(row: JSONObject, action: String) = store.run {
        val sid = planSid ?: return@run
        orcaCall(home.path, chatRequest("change_plan", "session_id" to sid, "id" to row.getString("id"), "action" to action))
        home.planChanged(JSONObject(orcaCall(home.path, chatRequest("has_plans"))).getBoolean("has"))
        readPlans(sid)
    }
    LaunchedEffect(planSid, scheduling) {
        if (planSid != null) try { readPlans(planSid) } catch (e: Exception) { store.error = chatError(e) }
    }
    var removing by remember { mutableStateOf(false) }
    fun reload() = store.run {
        store.reload()
        val tasks = store.snapshot?.agents.orEmpty()
        val current = tasks.find { it.id == home.agentThread?.sessionId } ?: tasks.firstOrNull()
        home.selectAgent(current?.id)
        permission = JSONObject(orcaCall(home.path, chatRequest("get_settings"))).string("permission")
    }
    LaunchedEffect(home) { reload() }
    Column(Modifier.fillMaxSize().safeDrawingPadding().imePadding().padding(horizontal = 12.dp),
        horizontalAlignment = Alignment.CenterHorizontally) {
        Row(Modifier.fillMaxWidth().heightIn(min = 56.dp), verticalAlignment = Alignment.CenterVertically) {
            SidebarButton()
            Text("Agent 任务", Modifier.weight(1f), fontWeight = FontWeight.Bold, style = MaterialTheme.typography.titleLarge)
            TextButton(onClick = { open(AppPage.Preferences) }) { Text("工具权限") }
            TextButton(onClick = { scheduling = true }, enabled = enabled && thread != null) { Text("计划") }
            Button(onClick = { creating = true }, enabled = enabled && data != null && thread?.draft.isNullOrBlank() && thread?.images.isNullOrEmpty()) { Text("新建") }
        }
        if (store.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        store.error?.let {
            Text(it, color = MaterialTheme.colorScheme.error)
            TextButton(onClick = ::reload) { Text("刷新") }
        }
        Text(when (permission) {
            "off" -> "工具已关闭。请在工具权限中开启后再执行任务。"
            "ask" -> "工具调用按需确认。任务消息与聊天分开保存。"
            "full" -> "已开启完整权限。任务消息与聊天分开保存。"
            else -> "任务使用独立会话。"
        }, color = chatMuted, style = MaterialTheme.typography.bodySmall)
        if (thread != null) Row(verticalAlignment = Alignment.CenterVertically) {
            Text("长期计划：${plans.size} 个", color = chatMuted, style = MaterialTheme.typography.bodySmall)
            key(thread.sessionId) { CommunityDrafts(store, thread.sessionId, enabled) }
        }
        if (data != null && data.agents.isEmpty()) {
            Spacer(Modifier.height(30.dp))
            Text("新建任务后，可以让 Agent 搜索网页、朗读文字或使用已启用的插件。", color = chatMuted)
        } else if (data != null && thread != null) key(thread) {
            val canSwitch = enabled && thread.draft.isBlank() && thread.images.isEmpty()
            Row(verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.weight(1f)) {
                    ChatChoice("任务", thread.sessionId, data.agents.map { it.id to it.title }, canSwitch, home::selectAgent)
                }
                TextButton(onClick = { removing = true }, enabled = enabled) { Text("移除") }
            }
            if (enabled && !canSwitch) Text("发送或清空草稿后可切换任务。", color = chatMuted)
            val model = data.selectedModel(if (thread.images.isEmpty()) "chat" else "vision")
            Conversation(thread, rememberLazyListState(), model, !store.busy, home.visible) { open(AppPage.Models) }
        }
    }
    if (scheduling && thread != null) AlertDialog(onDismissRequest = { scheduling = false },
        title = { Text("长期计划") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                store.error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                TextButton(enabled = enabled, onClick = {
                    store.run {
                        shareChoice = JSONObject(orcaCall(home.path,
                            chatRequest("study_sharing", "session_id" to thread.sessionId))).getBoolean("enabled")
                    }
                }) { Text("学习笔记共享") }
                for (row in plans) {
                    val active = row.getBoolean("enabled")
                    Text(row.getString("task"), fontWeight = FontWeight.Bold)
                    val repeat = row.optJSONObject("daily")?.let {
                        "每天 ${it.string("time")}（${it.string("zone")}）"
                    } ?: "每 ${row.getLong("minutes")} 分钟"
                    Text("$repeat · ${row.string("status")}")
                    if (active) Text("下次：" + java.text.DateFormat.getDateTimeInstance().format(java.util.Date(row.getLong("due") * 1000L)))
                    Row {
                        TextButton(enabled = enabled, onClick = { changePlan(row, if (active) "pause" else "resume") }) { Text(if (active) "暂停" else "恢复") }
                        TextButton(enabled = enabled, onClick = { deleting = row }) { Text("删除") }
                    }
                    HorizontalDivider()
                }
                Text("新增计划")
                OutlinedTextField(planTask, { planTask = it.take(8000) }, label = { Text("让 Agent 定时做什么") })
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("每天固定时间", Modifier.weight(1f))
                    Switch(checked = daily, onCheckedChange = { daily = it })
                }
                if (daily) {
                    OutlinedTextField(dailyTime, { dailyTime = it.take(5) }, label = { Text("当地时间 HH:mm") }, singleLine = true)
                    OutlinedTextField(dailyZone, { dailyZone = it.take(100) }, label = { Text("时区，例如 Asia/Shanghai") }, singleLine = true)
                } else {
                OutlinedTextField(planMinutes, { planMinutes = it.filter(Char::isDigit).take(6) }, label = { Text("间隔分钟，至少 5") }, singleLine = true)
                OutlinedTextField(planFirst, { planFirst = it.take(32) }, label = { Text("首次执行") }, singleLine = true,
                    supportingText = { Text("输入等待分钟（0 表示立即到期），或本地日期时间 YYYY-MM-DD HH:mm。留空使用重复间隔。") })
                Text("首次执行后按固定分钟数重复。", color = chatMuted, style = MaterialTheme.typography.bodySmall)
                }
                Text("到期后由当前 Agent 会话执行。需要确认的工具会在应用前台请求审批，插件每次都需确认。", color = chatMuted, style = MaterialTheme.typography.bodySmall)
            }
        },
        confirmButton = {
            TextButton(enabled = enabled && planTask.isNotBlank() &&
                (if (daily) dailyTime.length == 5 && dailyZone.isNotBlank() else (planMinutes.toLongOrNull() ?: 0) in 5L..525600L),
                onClick = {
                    val request = chatRequest("add_plan", "session_id" to thread.sessionId, "task" to planTask.trim())
                    if (daily) request.put("daily", JSONObject().put("time", dailyTime.trim()).put("zone", dailyZone.trim()))
                    else try {
                        val minutes = planMinutes.toLong()
                        val first = planFirstRun(planFirst, minutes)
                        request.put("minutes", minutes).put(first.first, first.second)
                    }
                    catch (e: IllegalArgumentException) {
                        store.error = e.message
                        return@TextButton
                    }
                    store.save(request) {
                        home.planChanged(true)
                        scheduling = false
                        planTask = ""
                        planMinutes = "1440"
                        planFirst = ""
                        scope.launch { reload() }
                    }
                }) { Text("保存") }
        }, dismissButton = { TextButton(onClick = { scheduling = false }) { Text("取消") } })
    shareChoice?.let { shared ->
        ChatConfirm(if (shared) "停止共享学习笔记？" else "共享学习笔记？",
            if (shared) "其他任务将不能再检索此任务的学习笔记。"
            else "使用同一人格的其他 Agent 任务可以按主题检索此任务的学习笔记。",
            if (shared) "停止共享" else "开启共享", { shareChoice = null }) {
            shareChoice = null
            store.run {
                orcaCall(home.path, chatRequest("study_sharing", "session_id" to planSid, "enabled" to !shared))
            }
        }
    }
    deleting?.let { row ->
        ChatConfirm("删除长期计划？", row.string("task"), "删除", { deleting = null }) {
            deleting = null
            changePlan(row, "delete")
        }
    }
    if (creating) AlertDialog(onDismissRequest = { creating = false }, title = { Text("新建 Agent 任务") },
        text = {
            OutlinedTextField(title, { title = it.take(80) }, label = { Text("任务名称") }, singleLine = true)
        }, confirmButton = {
            TextButton(enabled = enabled && title.isNotBlank() && thread?.draft.isNullOrBlank() && thread?.images.isNullOrEmpty(),
                onClick = {
                    creating = false
                    store.save(chatRequest("put_session", "kind" to "agent", "title" to title.trim(),
                        "persona_id" to "default", "isolated" to true)) {
                        home.selectAgent(JSONObject(it).getString("id"))
                        title = ""
                    }
                }) { Text("创建") }
        }, dismissButton = { TextButton(onClick = { creating = false }) { Text("取消") } })
    if (removing && thread != null) ChatConfirm("移除任务？", "将当前任务放入会话回收站，未发送的草稿会丢失。", "移除", { removing = false }) {
        removing = false
        store.save(chatRequest("trash", "session_id" to thread.sessionId)) { home.selectAgent(store.snapshot?.agents?.firstOrNull()?.id) }
    }
}

@Composable
private fun CommunityDrafts(store: ChatStore, sid: String, enabled: Boolean) {
    val context = LocalContext.current
    var drafts by remember { mutableStateOf<List<JSONObject>?>(null) }
    var index by remember { mutableIntStateOf(0) }
    suspend fun refresh() {
        val list = JSONArray(orcaCall(store.path, chatRequest("community_drafts", "session_id" to sid))).rows { it }
        index = index.coerceAtMost((list.size - 1).coerceAtLeast(0))
        drafts = list
    }
    TextButton(enabled = enabled, onClick = { store.run { index = 0; refresh() } }) { Text("社区草稿") }
    val list = drafts ?: return
    val row = list.getOrNull(index)
    fun close() { if (!store.busy) drafts = null }
    AlertDialog(onDismissRequest = ::close, title = { Text("社区草稿") }, text = {
        Column(Modifier.verticalScroll(rememberScrollState())) {
            store.error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            if (row == null) Text("暂无草稿，可让 Agent 起草日记、帖子或评论。")
            else key(row) {
                val kind = row.string("kind")
                val state = row.string("state")
                val editable = state == "draft"
                val names = mapOf("qzone_diary" to "QQ 空间日记", "qzone_reply" to "QQ 空间回复",
                    "bili_comment" to "B 站评论", "heybox_post" to "小黑盒发帖", "heybox_comment" to "小黑盒评论")
                val fields = mapOf("topic" to "选题", "angle" to "角度", "target" to "目标（更换需重新起草）", "body" to "正文", "source" to "依据链接")
                val values = remember { mutableStateMapOf<String, String>().apply { fields.keys.forEach { put(it, row.string(it)) } } }
                val numeric = row.optBoolean("numeric")
                var reviewed by remember(row.getLong("version")) { mutableStateOf(false) }
                fun change(action: String) = store.run {
                    val request = chatRequest("change_community_draft", "session_id" to sid, "id" to row.string("id"),
                        "version" to row.getLong("version"), "action" to action)
                    if (action == "handoff" && numeric && reviewed) request.put("numbers_reviewed_version", row.getLong("version"))
                    if (action == "edit") request.put("draft", JSONObject(values.toMap()).put("kind", kind))
                    val result = orcaCall(store.path, request)
                    try {
                        if (action == "handoff") {
                            val clipboard = context.getSystemService(android.content.ClipboardManager::class.java)
                            checkNotNull(clipboard).setPrimaryClip(android.content.ClipData.newPlainText("社区正文", JSONObject(result).getString("body")))
                        }
                    } finally { refresh() }
                }
                val dirty = values.any { (k,v) -> row.string(k) != v }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    TextButton(enabled = enabled && !dirty && index > 0, onClick = { index-- }) { Text("上一条") }
                    Text("${index+1}/${list.size}")
                    TextButton(enabled = enabled && !dirty && index < list.lastIndex, onClick = { index++ }) { Text("下一条") }
                }
                Text("${names[kind]} · 第 ${row.getLong("version")} 版")
                fields.forEach { (k,title) ->
                    if (k != "target" || row.string(k).isNotEmpty()) OutlinedTextField(values[k].orEmpty(),
                        { reviewed = false; values[k] = it }, readOnly = !editable || k == "target", enabled = enabled, label = { Text(title) }, modifier = Modifier.fillMaxWidth())
                }
                if (editable) {
                    val issues = row.getJSONArray("issues")
                    Text(if (dirty) "请先保存并重新检查" else if (issues.length() > 0) issues.join("；").replace("\"", "") else "请人工核对数字和来源。复制后需自行到平台发布。")
                    TextButton(enabled = enabled && dirty, onClick = { change("edit") }) { Text("保存并重新检查") }
                    if (numeric && !dirty && issues.length() == 0) {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Checkbox(checked = reviewed, onCheckedChange = { reviewed = it }, enabled = enabled)
                            Text("已对照来源核实本版数字、单位、时间和比较基准")
                        }
                    }
                    Button(enabled = enabled && !dirty && issues.length() == 0 && (!numeric || reviewed), onClick = { change("handoff") }) { Text("已核对，确认复制正文") }
                }
                if (state == "unknown") {
                    Text("发布结果待核实，请先查看平台记录。")
                    if (kind == "qzone_diary" || kind == "heybox_post") {
                        val uriHandler = androidx.compose.ui.platform.LocalUriHandler.current
                        val qzone = kind == "qzone_diary"
                        TextButton(enabled = enabled, onClick = { store.run {
                            val clipboard = context.getSystemService(android.content.ClipboardManager::class.java)
                            checkNotNull(clipboard).setPrimaryClip(android.content.ClipData.newPlainText("社区标题", row.string("topic")))
                        } }) { Text("复制标题") }
                        TextButton(enabled = enabled, onClick = { store.run {
                            uriHandler.openUri(if (qzone) "https://i.qq.com/" else "https://www.xiaoheihe.cn/app/bbs/")
                        } }) { Text(if (qzone) "打开 QQ 空间" else "打开小黑盒") }
                    }
                    TextButton(enabled = enabled, onClick = { change("sent") }) { Text("已手动发布") }
                    TextButton(enabled = enabled, onClick = { change("unsent") }) { Text("核实未发布，恢复草稿") }
                } else {
                    if (state == "reported") {
                        val receipt = row.opt("platform_receipt") as? String
                        Text(if (receipt.isNullOrBlank()) "本人已标记发布" else "平台已确认 · 回执 $receipt")
                    }
                    TextButton(enabled = enabled, onClick = { change("delete") }) { Text("删除本地记录") }
                }
            }
        }
    }, confirmButton = { TextButton(enabled = !store.busy, onClick = ::close) { Text("关闭") } })
}
