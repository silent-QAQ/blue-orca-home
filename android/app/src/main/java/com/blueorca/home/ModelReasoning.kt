package com.blueorca.home

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.json.JSONObject

internal data class ReasoningOptions(
    val model: ChatModel, val revision: Long, val response: String, val request: String, val fill: Boolean,
) {
    companion object {
        suspend fun load(path: String, model: ChatModel): ReasoningOptions {
            val raw = orcaCall(path, chatRequest("model_compatibility", "model_id" to model.id))
            val result = JSONObject(raw)
            val config = result.optJSONObject("reasoning_compatibility")
            return ReasoningOptions(model, result.getLong("compatibility_revision"),
                config?.string("response_field").orEmpty(), config?.string("request_field").orEmpty(),
                config?.optBoolean("fill_missing") == true)
        }
    }

    fun saveRequest(): JSONObject {
        val config = if (response.isEmpty() && request.isEmpty() && !fill) JSONObject.NULL else JSONObject()
            .put("response_field", response).put("request_field", request).put("fill_missing", fill)
        return chatRequest("model_compatibility", "model_id" to model.id, "expected_revision" to revision,
            "reasoning_compatibility" to config)
    }
}

@Composable
internal fun ReasoningEditor(store: ChatStore, options: ReasoningOptions, dismiss: () -> Unit, saved: () -> Unit) {
    var draft by remember(options) { mutableStateOf(options) }
    val enabled = !store.busy
    val normalized = draft.copy(response = draft.response.trim(), request = draft.request.trim())
    AlertDialog(
        onDismissRequest = { if (enabled) dismiss() },
        title = { Text("思考兼容") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState()),
                    verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Text(options.model.name, maxLines = 2, overflow = TextOverflow.Ellipsis)
                    Text("仅对这个模型生效，不会开启思考模式。留空使用默认字段。", color = chatMuted)
                    OutlinedTextField(draft.response, { draft = draft.copy(response = it) },
                        modifier = Modifier.fillMaxWidth(), enabled = enabled, singleLine = true,
                        label = { Text("读取字段路径") }, placeholder = { Text("例如 extra.thought") },
                        supportingText = { Text("从 delta 下读取，用点分隔，最多 8 层。") })
                    OutlinedTextField(draft.request, { draft = draft.copy(request = it) },
                        modifier = Modifier.fillMaxWidth(), enabled = enabled, singleLine = true,
                        label = { Text("回传字段名") }, placeholder = { Text("reasoning_content") },
                        supportingText = { Text("仅限单个字段名。两项均限 128 个字符，支持英文、数字和下划线。") })
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        Text("缺失时补空串（实验性）", Modifier.weight(1f))
                        Switch(checked = draft.fill, onCheckedChange = { draft = draft.copy(fill = it) },
                            enabled = enabled)
                    }
                    Text("开启后，需要思考文本的工具调用即使缺少该文本也会继续。仅在服务明确支持时开启。",
                        color = if (draft.fill) MaterialTheme.colorScheme.error else chatMuted)
                    TextButton(enabled = enabled, onClick = {
                        draft = options.copy(response = "", request = "", fill = false)
                    }) { Text("恢复默认（保存后生效）") }
                }
                store.error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            }
        },
        confirmButton = {
            TextButton(enabled = enabled && normalized != options, onClick = {
                store.save(normalized.saveRequest()) { saved() }
            }) { Text(if (enabled) "保存" else "保存中…") }
        },
        dismissButton = { TextButton(enabled = enabled, onClick = dismiss) { Text("取消") } },
    )
}
