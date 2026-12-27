package com.blueorca.home

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.json.JSONObject

@Composable
internal fun ChatSessions(store: ChatStore, data: ChatSnapshot, selected: String?, showPersonas: Boolean, open: (String) -> Unit) {
    var tab by remember(showPersonas) { mutableIntStateOf(if (showPersonas) 1 else 0) }
    var session by remember { mutableStateOf<ChatSession?>(null) }
    var persona by remember { mutableStateOf<ChatPersona?>(null) }
    var trash by remember { mutableStateOf<ChatSession?>(null) }
    val enabled = !store.busy
    fun cancel() {
        if (!enabled) return
        session = null
        persona = null
        store.error = null
    }
    BackHandler(session != null || persona != null, ::cancel)
    session?.let { row ->
        var title by remember { mutableStateOf(row.title) }
        var identity by remember { mutableStateOf(row.persona) }
        var isolated by remember { mutableStateOf(row.isolated) }
        Column(Modifier.verticalScroll(rememberScrollState()).padding(vertical = 10.dp)) {
            ChatCard {
                Text(if (row.id.isBlank()) "新建会话" else "编辑会话", fontWeight = FontWeight.Bold)
                OutlinedTextField(title, { title = it }, Modifier.fillMaxWidth(), enabled = enabled, singleLine = true,
                    label = { Text("会话标题") })
                ChatChoice("人格", identity, data.personas.map { it.id to it.name }, enabled) { identity = it }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("仅看当前人格历史", Modifier.weight(1f))
                    Switch(isolated, { isolated = it }, enabled = enabled)
                }
                Text("开启后，历史、检索和召回只使用当前人格的消息。共享记忆与本会话记忆仍可使用。",
                    color = chatMuted, style = MaterialTheme.typography.bodySmall)
                ChatSave(enabled, title.isNotBlank() && identity.isNotBlank(), ::cancel) {
                    store.save(chatRequest("put_session", "id" to row.id.ifEmpty { null }, "title" to title.trim(),
                        "persona_id" to identity, "isolated" to isolated)) { open(JSONObject(it).getString("id")) }
                }
            }
        }
        return
    }
    persona?.let { row ->
        var name by remember { mutableStateOf(row.name) }
        var prompt by remember { mutableStateOf(row.prompt) }
        Column(Modifier.verticalScroll(rememberScrollState()).padding(vertical = 10.dp)) {
            ChatCard {
                Text(if (row.id.isBlank()) "新建人格" else "编辑人格", fontWeight = FontWeight.Bold)
                OutlinedTextField(name, { name = it }, Modifier.fillMaxWidth(), enabled = enabled, singleLine = true,
                    label = { Text("人格名称") })
                OutlinedTextField(prompt, { prompt = it }, Modifier.fillMaxWidth(), enabled = enabled, minLines = 4,
                    maxLines = 12, label = { Text("人格提示词") })
                if (row.id.isNotEmpty()) Text("修改将影响使用此人格的所有会话。", color = chatMuted)
                ChatSave(enabled, name.isNotBlank() && prompt.isNotBlank(), ::cancel) {
                    store.save(chatRequest("put_persona", "id" to row.id.ifEmpty { null }, "name" to name.trim(),
                        "prompt" to prompt.trim())) { persona = null }
                }
            }
        }
        return
    }
    ChatTabs(listOf("会话", "人格", "回收站"), tab, enabled) { tab = it; store.error = null }
    key(tab) {
        LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp)) {
            when (tab) {
                0 -> {
                    item {
                        Button(onClick = { session = ChatSession("", "", data.personas.firstOrNull()?.id.orEmpty(), true) },
                            modifier = Modifier.fillMaxWidth(), enabled = enabled && data.personas.isNotEmpty()) { Text("新建会话") }
                        if (data.personas.isEmpty()) Text("请先新建人格。")
                    }
                    items(data.sessions, key = { it.id }) { row ->
                        ChatCard {
                            Text(row.title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold)
                            val name = data.personas.find { it.id == row.persona }?.name ?: "未指定人格"
                            Text(name + if (row.isolated) " · 仅当前人格" else " · 全部人格", color = chatMuted)
                            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                                TextButton(onClick = { open(row.id) }, enabled = enabled) { Text(if (row.id == selected) "当前会话" else "进入") }
                                TextButton(onClick = { session = row }, enabled = enabled) { Text("编辑") }
                                TextButton(onClick = { trash = row }, enabled = enabled) { Text("移入回收站") }
                            }
                        }
                    }
                }
                1 -> {
                    item { Button(onClick = { persona = ChatPersona("", "", "") }, enabled = enabled,
                        modifier = Modifier.fillMaxWidth()) { Text("新建人格") } }
                    items(data.personas, key = { it.id }) { row ->
                        ChatCard {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                Text(row.name, Modifier.weight(1f), fontWeight = FontWeight.Bold)
                                TextButton(onClick = { persona = row }, enabled = enabled) { Text("编辑人格") }
                            }
                            Text(row.prompt, maxLines = 4, overflow = TextOverflow.Ellipsis, color = chatMuted)
                            OutlinedButton(onClick = { session = ChatSession("", "", row.id, true) }, enabled = enabled) {
                                Text("用此人格新建会话")
                            }
                        }
                    }
                }
                else -> {
                    if (data.trash.isEmpty()) item { Text("回收站是空的。", color = chatMuted) }
                    items(data.trash, key = { it.id }) { row ->
                        ChatCard {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                Text(row.title, Modifier.weight(1f))
                                TextButton(onClick = { store.save(chatRequest("restore", "session_id" to row.id)) {
                                    if (!row.id.startsWith("agent:") && !row.id.startsWith("design:")) open(row.id)
                                } }, enabled = enabled) { Text("恢复会话") }
                            }
                        }
                    }
                }
            }
        }
    }
    trash?.let { row ->
        ChatConfirm("移入回收站？", "可在回收站中恢复“${row.title}”。", "移入回收站", { trash = null }) {
            trash = null
            store.save(chatRequest("trash", "session_id" to row.id)) {}
        }
    }
}

@Composable
internal fun ChatSave(enabled: Boolean, valid: Boolean, cancel: () -> Unit, save: () -> Unit) {
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
        TextButton(onClick = cancel, enabled = enabled) { Text("取消") }
        Button(onClick = save, enabled = enabled && valid) { Text("保存") }
    }
}

@Composable
internal fun ChatTabs(labels: List<String>, selected: Int, enabled: Boolean, select: (Int) -> Unit) {
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        labels.forEachIndexed { index, label ->
            if (selected == index) Button(onClick = {}, modifier = Modifier.weight(1f), contentPadding = PaddingValues(4.dp)) { Text(label) }
            else TextButton(onClick = { select(index) }, modifier = Modifier.weight(1f), enabled = enabled) { Text(label) }
        }
    }
}
