package com.blueorca.home

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayOutputStream

private class ImportPreview(val config: JSONObject, val info: JSONObject) {
    private fun strings(key: String) = info.getJSONArray(key).let { rows -> List(rows.length()) { rows.getString(it) } }
    val models = strings("models")
    val speech = strings("tts").toSet()
}

@Composable
internal fun QuickAiImport(store: ChatStore, notify: (String) -> Unit, onImported: (String) -> Unit) {
    val context = LocalContext.current
    var preview by remember { mutableStateOf<ImportPreview?>(null) }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) store.run {
            notify("")
            val config = withContext(Dispatchers.IO) {
                val stream = context.contentResolver.openInputStream(uri) ?: error("无法打开配置文件")
                stream.use {
                    val buffer = ByteArray(8192)
                    val bytes = ByteArrayOutputStream()
                    while (true) {
                        val n = it.read(buffer)
                        if (n < 0) break
                        require(bytes.size() + n <= 96 * 1024) { "配置文件不能超过 96 KiB" }
                        bytes.write(buffer, 0, n)
                    }
                    try { JSONObject(bytes.toString("UTF-8")) }
                    catch (_: Exception) { error("请选择有效的 AI 配置 JSON 文件") }
                }
            }
            preview = ImportPreview(config, JSONObject(orcaCall(store.path, chatRequest("ai_preview", "config" to config))))
        }
    }
    FilledTonalButton(onClick = { picker.launch(arrayOf("application/json", "text/plain", "application/octet-stream")) },
        enabled = !store.busy, modifier = Modifier.fillMaxWidth()) { Text("快捷导入 AI 配置") }
    val current = preview ?: return
    var selected by remember(current) { mutableStateOf(current.models.toSet()) }
    val revision = current.info.getLong("revision")
    AlertDialog(onDismissRequest = { preview = null }, title = { Text("导入 ${current.info.getString("name")}") },
        text = {
            Column {
                Text(current.info.getString("base_url"))
                if (current.info.getString("base_url").startsWith("http://")) Text("本机地址指这台手机。电脑上的网关请从 HTTPS 地址导出。", color = chatMuted)
                if (revision > 0) Text("将更新此连接的调用密钥，保留原有绑定。")
                TextButton(onClick = { selected = if (selected.size == current.models.size) emptySet() else current.models.toSet() }) {
                    Text(if (selected.size == current.models.size) "取消全选" else "全选")
                }
                LazyColumn(Modifier.heightIn(max = 290.dp)) {
                    items(current.models, key = { it }) { name ->
                        Row(Modifier.fillMaxWidth().clickable {
                            selected = if (name in selected) selected - name else selected + name
                        }.padding(vertical = 9.dp), verticalAlignment = Alignment.CenterVertically) {
                            Checkbox(name in selected, onCheckedChange = null)
                            Text(if (name in current.speech) "语音 · $name" else name, Modifier.padding(start = 8.dp))
                        }
                    }
                }
            }
        },
        dismissButton = { TextButton(onClick = { preview = null }) { Text("取消") } },
        confirmButton = { Button(enabled = selected.isNotEmpty() && !store.busy, onClick = {
            val chosen = current.models.filter { it in selected }
            val config = current.config.put("models", JSONArray(chosen)).put("tts", JSONArray(chosen.filter { it in current.speech }))
            preview = null
            store.save(chatRequest("ai_import", "config" to config, "revision" to revision)) { raw ->
                val result = JSONObject(raw)
                val count = result.getInt("added")
                onImported(result.getString("id"))
                notify("已选中导入的连接，新增 $count 个模型，已有 ${chosen.size-count} 个。请在上方选择用途并绑定。")
            }
        }) { Text("导入 ${selected.size} 项") } })
}
