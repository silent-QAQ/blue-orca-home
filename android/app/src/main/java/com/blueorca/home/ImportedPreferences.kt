package com.blueorca.home

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

@Composable
internal fun ImportedPreferences(path: String, revision: Int, enabled: Boolean) {
    var items by remember { mutableStateOf<List<JSONObject>>(emptyList()) }
    var selected by remember { mutableStateOf<JSONObject?>(null) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf("") }
    val scope = rememberCoroutineScope()
    LaunchedEffect(path, revision) {
        selected = null
        error = ""
        items = emptyList()
        try {
            val list = JSONArray(orcaCall(path, JSONObject().put("op", "backup_pending_settings")))
            items = List(list.length()) { list.getJSONObject(it) }
        } catch (e: CancellationException) { throw e }
        catch (_: Exception) { error = "暂时无法读取待恢复的插件设置。" }
    }
    if (error.isNotEmpty()) Text(error, color = MaterialTheme.colorScheme.error)
    if (items.isEmpty()) return
    HorizontalDivider()
    Text("待恢复的插件设置 · ${items.size}", style = MaterialTheme.typography.titleMedium)
    Text("先安装相同版本和摘要的插件，再逐项确认。应用设置不会授予权限。")
    items.forEach { item ->
        OutlinedButton({ selected = item }, enabled = enabled && !busy, modifier = Modifier.fillMaxWidth()) {
            Text(item.getString("id"))
        }
    }
    selected?.let { item ->
        fun submit(apply: Boolean) {
            if (busy || !enabled) return
            busy = true
            error = ""
            scope.launch {
                try {
                    val op = if (apply) "backup_apply_settings" else "backup_discard_settings"
                    val req = JSONObject().put("op",op).put("confirm",true).put("id",item.getString("id"))
                        .put("sha256",item.getString("sha256")).put("settings",item.getJSONObject("settings"))
                    orcaCall(path,req)
                    items = items.filterNot { it === item }
                } catch (e: CancellationException) { throw e }
                catch (_: Exception) { error = "操作未完成，请核对插件包摘要并等待其他任务结束。" }
                finally { busy = false; selected = null }
            }
        }
        AlertDialog(onDismissRequest = { if (!busy) selected = null },
            title = { Text("${item.getString("id")} 的设置") },
            text = {
                Column(Modifier.heightIn(max = 360.dp).verticalScroll(rememberScrollState())) {
                    Text("应用将覆盖此插件当前的文本设置。丢弃只移除这份待恢复内容。")
                    Text("SHA-256\n${item.getString("sha256")}", style = MaterialTheme.typography.bodySmall)
                    Text(item.getJSONObject("settings").toString(2))
                }
            },
            dismissButton = { TextButton({ submit(false) }, enabled = !busy && enabled) { Text("丢弃") } },
            confirmButton = { Button({ submit(true) }, enabled = !busy && enabled) { Text("确认应用") } })
    }
}
