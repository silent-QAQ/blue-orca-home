package com.blueorca.home

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import org.json.JSONObject

@Composable
internal fun AgentPage(home: HomeRuntime, open: (AppPage) -> Unit) {
    val scope = rememberCoroutineScope()
    val store = remember(home) { ChatStore(home.path, scope) }
    val thread = home.agentThread
    val data = store.snapshot
    val enabled = !store.busy && thread?.turn == null
    var permission by remember { mutableStateOf("") }
    var creating by remember { mutableStateOf(false) }
    var title by remember { mutableStateOf("") }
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
