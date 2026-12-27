package com.blueorca.home

import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.ui.platform.LocalContext
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.ByteArrayOutputStream
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

private data class PluginPrompt(val title: String, val detail: String, val action: String, val request: JSONObject)

private fun JSONArray.pluginStrings() = List(length()) { getString(it) }

@Composable
internal fun PluginPage(path: String, back: () -> Unit) {
    BackHandler { back() }
    val scope = rememberCoroutineScope()
    var plugins by remember(path) { mutableStateOf(emptyList<JSONObject>()) }
    var inFlight by remember(path) { mutableIntStateOf(0) }
    val busy = inFlight > 0
    var runningId by remember(path) { mutableStateOf<String?>(null) }
    var generation by remember(path) { mutableStateOf(0L) }
    var error by remember { mutableStateOf("") }
    var prompt by remember { mutableStateOf<PluginPrompt?>(null) }
    var output by remember { mutableStateOf<Pair<String, String>?>(null) }
    fun perform(request: JSONObject? = null) {
        val op = request?.optString("op")
        val revoking = op == "plugin_revoke" && runningId != null && runningId == request?.optString("id")
        if (inFlight > 0 && !(inFlight == 1 && revoking)) return
        generation += 1
        val ticket = generation
        if (op == "plugin_run") runningId = request?.optString("id")
        inFlight++
        error = ""
        output = null
        scope.launch {
            try {
                if (request != null) {
                    try {
                        val response = JSONObject(orcaCall(path, request))
                        if (ticket != generation) return@launch
                        if (response.has("result")) output = request.getString("id") to response.getString("result")
                    } catch (e: CancellationException) { throw e } catch (e: Exception) {
                        if (ticket != generation) return@launch
                        error = e.message ?: "操作失败"
                    }
                }
                // Refresh even after a trap so the user can see and reload a faulted plugin.
                val rows = JSONObject(orcaCall(path, JSONObject().put("op", "plugin_list"))).getJSONArray("plugins")
                if (ticket == generation) plugins = List(rows.length()) { rows.getJSONObject(it) }
            } catch (e: CancellationException) { throw e } catch (e: Exception) {
                if (ticket == generation) error = e.message ?: "插件列表暂不可用"
            } finally {
                // Generation controls publication only. Both the run and its
                // concurrent revoke must finish before unrelated actions resume.
                if (op == "plugin_run") runningId = null
                inFlight--
            }
        }
    }
    val resolver = LocalContext.current.contentResolver
    val pickPackage = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri == null || inFlight != 0) return@rememberLauncherForActivityResult
        inFlight++
        error = ""
        scope.launch {
            try {
                val request = withContext(Dispatchers.IO) {
                    val bytes = ByteArrayOutputStream()
                    resolver.openInputStream(uri)?.use { input ->
                        val block = ByteArray(8192)
                        while (true) {
                            val n = input.read(block)
                            if (n < 0) break
                            require(n > 0 && bytes.size() + n <= 512 * 1024)
                            bytes.write(block, 0, n)
                        }
                    } ?: error("文件不可读")
                    val pkg = JSONObject(bytes.toByteArray().decodeToString(throwOnInvalidSequence = true))
                    // Build a new request. A file cannot choose an operation, grants or source.
                    JSONObject().put("op", "plugin_preview").put("source", "local")
                        .put("manifest", pkg.get("manifest")).put("wasm_base64", pkg.get("wasm_base64"))
                        .put("size", pkg.get("size")).put("sha256", pkg.get("sha256"))
                }
                val info = JSONObject(orcaCall(path, request))
                val id = info.getString("id")
                val previous = plugins.firstOrNull { it.getString("id") == id }
                val action = if (previous == null) "安装" else "更新"
                val permissions = info.getJSONArray("permissions").pluginStrings().joinToString("\n").ifEmpty { "无" }
                val detail = buildString {
                    appendLine("插件 ID  $id")
                    appendLine("版本  ${info.getString("version")}")
                    appendLine("工具  ${info.getJSONArray("tools").rows { it.getString("name") }.joinToString("、")}")
                    previous?.let { appendLine("当前版本  ${it.getString("version")}，更新会撤销已有授权。") }
                    appendLine("请求权限\n$permissions")
                    appendLine("SHA-256\n${info.getString("sha256")}")
                    append("摘要已核对。请自行确认来源可信，安装后须单独授权。")
                }
                request.put("op", if (previous == null) "plugin_install" else "plugin_update")
                prompt = PluginPrompt("${action}本地插件？", detail, action, request)
            } catch (e: CancellationException) { throw e }
            catch (e: IllegalStateException) { error = e.message ?: "无法校验插件包" }
            catch (_: Exception) { error = "无法读取插件包，请选择不超过 512 KiB 的有效 JSON 文件。" }
            finally { inFlight-- }
        }
    }
    LaunchedEffect(path) { perform() }
    Column(Modifier.fillMaxSize().safeDrawingPadding().imePadding().padding(horizontal = 16.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            SidebarButton()
            TextButton(onClick = back) { Text("返回") }
            Text("插件管理", Modifier.weight(1f), style = MaterialTheme.typography.titleLarge)
            TextButton(onClick = { perform() }, enabled = !busy) { Text("刷新") }
        }
        if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        if (error.isNotBlank()) Text(error, color = MaterialTheme.colorScheme.error)
        LazyColumn(Modifier.fillMaxSize(), verticalArrangement = Arrangement.spacedBy(12.dp),
            contentPadding = PaddingValues(vertical = 12.dp)) {
            item {
                Text("手机支持 Core Wasm 插件。外部进程插件（sidecar）仅在 Windows 和 Linux 上可用。",
                    style = MaterialTheme.typography.bodySmall)
                OutlinedButton(onClick = { pickPackage.launch(arrayOf("application/json", "text/plain", "application/octet-stream")) },
                    enabled = !busy && prompt == null) { Text("导入或更新本地插件包") }
            }
            if (plugins.none { it.optString("id") == "demo.echo" }) item {
                ChatCard {
                    Text("回声便签", style = MaterialTheme.typography.titleMedium)
                    Text("试试本地运行的 Wasm 插件。给文字加上前缀，再读回上次保存的原文。")
                    Button(onClick = {
                        prompt = PluginPrompt("安装回声便签？", "来自应用随附示例，请求读写自己的本机存储和读取设置。安装后需分别授权。", "安装",
                            JSONObject().put("op", "plugin_install_example"))
                    }, enabled = !busy) { Text("安装示例") }
                }
            }
            items(plugins, key = { it.getString("id") }) { plugin ->
                val id = plugin.getString("id")
                key(plugin.getString("sha256")) {
                    PluginCard(plugin, !busy, runningId == id, output?.takeIf { it.first == id }?.second,
                        { perform(it) }, { prompt = it })
                }
            }
        }
    }
    prompt?.let { ask ->
        ChatConfirm(ask.title, ask.detail, ask.action, { prompt = null }) {
            prompt = null
            perform(ask.request)
        }
    }
}

@Composable
private fun PluginCard(plugin: JSONObject, enabled: Boolean, running: Boolean, output: String?,
                       send: (JSONObject) -> Unit, confirm: (PluginPrompt) -> Unit) {
    val id = plugin.getString("id")
    val name = plugin.getString("name")
    val status = plugin.getString("status")
    val granted = plugin.getJSONArray("granted").pluginStrings()
    val permissions = plugin.getJSONArray("permissions").pluginStrings()
    val settings = plugin.getJSONObject("settings")
    val tools = plugin.getJSONArray("tools").rows { it }
    val tasks = plugin.optJSONArray("tasks")?.rows { it } ?: emptyList()
    val digest = plugin.getString("sha256")
    var selected by remember(id, digest) { mutableStateOf(tools.first().getString("name")) }
    val tool = tools.first { it.getString("name") == selected }
    val rights = tool.optJSONArray("permissions")?.pluginStrings() ?: permissions
    val available = tool.getJSONArray("granted").pluginStrings()
    val domains = available.filter { it.startsWith("net:https://") }
    val local = available.filter { it == "kv" || it == "config" }
    var once by remember(selected, digest, plugin.getLong("revision")) { mutableStateOf(emptySet<String>()) }
    val source = when (plugin.getString("source")) {
        "example" -> "随附示例"
        "market" -> "云端市场"
        else -> "本地导入"
    }
    var detail by remember { mutableStateOf(false) }
    fun request(op: String) = JSONObject().put("op", "plugin_$op").put("id", id)
        .put("expected_sha256", plugin.getString("sha256"))
    ChatCard {
        Text(name, style = MaterialTheme.typography.titleMedium)
        val state = when (status) { "enabled" -> "已启用"; "faulted" -> "故障"; else -> "已停用" }
        Text("$state · $source · ${plugin.getString("version")}", color = MaterialTheme.colorScheme.primary)
        Text(plugin.optString("description"))
        if (!plugin.isNull("last_error")) Text(plugin.getString("last_error"), color = MaterialTheme.colorScheme.error)
        TextButton(onClick = { detail = !detail }) { Text(if (detail) "收起包信息" else "查看包信息") }
        if (detail) SelectionContainer { Text("$id\nSHA-256  ${plugin.getString("sha256")}", style = MaterialTheme.typography.bodySmall) }
        if (tasks.isNotEmpty()) {
            HorizontalDivider()
            Text("后台任务", style = MaterialTheme.typography.titleSmall)
            for (task in tasks) {
                val taskId = task.getString("id")
                val taskState = when (task.getString("state")) {
                    "scheduled" -> "等待运行"
                    "running" -> "正在运行"
                    "completed" -> "已完成"
                    "cancelled" -> "已取消"
                    else -> task.getString("state")
                }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) {
                        Text(taskId)
                        Text("$taskState · 尝试 ${task.getInt("attempts")}", style = MaterialTheme.typography.bodySmall)
                    }
                    if (task.getString("state") in listOf("scheduled", "running")) {
                        TextButton(enabled = enabled, onClick = {
                            send(request("task_cancel").put("task_id", taskId))
                        }) { Text("取消") }
                    }
                }
            }
        }
        HorizontalDivider()
        for (permission in permissions) {
            val network = permission.startsWith("net:https://")
            val title = when {
                permission == "kv" -> "读写自己的本机存储"
                permission == "config" -> "读取本插件设置"
                network -> "访问 ${permission.removePrefix("net:")}"
                else -> permission
            }
            val allowed = permission in granted
            val message = if (network) {
                "${permission.removePrefix("net:")}\n\n插件 $id 可能把输入、已授权的设置或本机数据发给该网站。每次运行仍须勾选。撤销无法收回已发出的数据。"
            } else "$name（$id）将获得此权限，直至撤销、升级或卸载。"
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(title, Modifier.weight(1f))
                TextButton(enabled = (enabled || (running && allowed)) && (allowed || network || permission in listOf("kv", "config")), onClick = {
                    if (allowed) send(request("revoke").put("permission", permission))
                    else confirm(PluginPrompt(if (network) "允许访问这个网站？" else "允许$title？", message, "允许",
                        request("grant").put("permission", permission)))
                }) { Text(if (allowed) "撤销" else "授权") }
            }
        }
        if (settings.length() > 0) {
            val properties = plugin.getJSONObject("config").getJSONObject("properties")
            val values = remember(settings.toString()) {
                mutableStateMapOf<String, String>().apply {
                    settings.keys().forEach { k -> put(k, settings.getString(k)) }
                }
            }
            values.keys.sorted().forEach { k ->
                val title = properties.getJSONObject(k).optString("title").ifBlank { k }
                OutlinedTextField(values[k].orEmpty(), { if (it.toByteArray().size <= 512) values[k] = it },
                    Modifier.fillMaxWidth(), label = { Text(title) }, enabled = enabled, singleLine = true)
            }
            Text("设置保存在本机，请勿填写密码或密钥。", style = MaterialTheme.typography.bodySmall)
            OutlinedButton(onClick = { send(request("configure").put("settings", JSONObject(values.toMap()))) },
                enabled = enabled && values.any { settings.getString(it.key) != it.value }) { Text("保存设置") }
        }
        if (status == "enabled") {
            HorizontalDivider()
            ChatChoice("工具", selected, tools.map { it.getString("name") to it.getString("name") }, enabled) { selected = it }
            Text(tool.getString("description").ifBlank { selected })
            if (!tool.optBoolean("agent", true)) Text("仅手动运行", style = MaterialTheme.typography.bodySmall)
            val missing = rights.filterNot { it in granted }
            if (missing.isNotEmpty()) Text("未授权：${missing.joinToString("、")}。需要时可在上方授权。",
                style = MaterialTheme.typography.bodySmall)
            val input = key(id, digest, selected) { PluginInput(tool, enabled) }
            if (domains.isNotEmpty()) {
                Text("仅本次运行允许访问", style = MaterialTheme.typography.titleSmall)
                Text("不勾选就不会联网。勾选后，插件可将输入和已获准读取的数据发送到所选网站。", style = MaterialTheme.typography.bodySmall)
                for (domain in domains) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Checkbox(checked = domain in once, enabled = enabled, onCheckedChange = { selected ->
                            once = if (selected) once + domain else once - domain
                        })
                        Text(domain.removePrefix("net:"), Modifier.weight(1f))
                    }
                }
            }
            Button(onClick = {
                val session = local + domains.filter { it in once }
                once = emptySet()
                send(request("run").put("tool", selected).put("input", input)
                    .put("expected_revision", plugin.getLong("revision"))
                    .put("session_permissions", JSONArray(session)))
            }, enabled = enabled && input != null, modifier = Modifier.fillMaxWidth()) { Text("运行 $selected") }
            if (output != null) SelectionContainer { Text("运行结果\n${output.ifEmpty { "（空）" }}") }
        }
        Row {
            if (status == "disabled") TextButton(onClick = { send(request("enable")) }, enabled = enabled) { Text("启用") }
            else {
                TextButton(onClick = { send(request("disable")) }, enabled = enabled) { Text("停用") }
                TextButton(onClick = { send(request("reload")) }, enabled = enabled) { Text("重载") }
            }
            Spacer(Modifier.weight(1f))
            TextButton(onClick = {
                confirm(PluginPrompt("卸载$name？", "卸载后清除所有授权，保留本机数据和设置。重装同一 ID 的插件后可重新授权读取。", "卸载", request("remove")))
            }, enabled = enabled) { Text("卸载", color = MaterialTheme.colorScheme.error) }
        }
    }
}
