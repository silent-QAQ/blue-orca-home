package com.blueorca.home

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import com.blueorca.home.ffi.*
import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

private fun newConnection() = ConnectionInfo(UUID.randomUUID().toString(), "", "openai-compatible", "", true, 60u, 0L, false)

// 大肥鱼反代只监听本机。不要匹配远端主机、其他端口或自定义前缀。
private val gatewayAddress = Regex("""http://(?:127\.0\.0\.1|localhost):7863(?:/v1(?:/models|/chat/completions)?)?/*""")
internal const val WORKBUDDY_BASE = "http://127.0.0.1:7863/v1"
internal fun isLocalGateway(address: String) = gatewayAddress.matches(address.trim())

private fun failure(e: Exception) = when (e) {
    is CancellationException -> throw e
    is ConnectionException.Invalid -> "请检查名称、协议和地址。地址须以 https:// 或 http:// 开头，不能包含账号、参数或片段。"
    is ConnectionException.Conflict -> "连接已更改或已删除。请返回列表并刷新。"
    is ConnectionException.KeyRequired -> "地址或协议已修改，请重新输入密钥或勾选清除。"
    is ConnectionException.KeyUnavailable -> "系统密钥库不可用，未保存。请解锁设备后重试。"
    else -> "无法操作本地数据，请检查存储空间后重试。"
}

@Composable
internal fun Connections(path: String, exit: () -> Unit) {
    val scope = rememberCoroutineScope()
    var rows by remember { mutableStateOf<List<ConnectionInfo>>(emptyList()) }
    var edit by remember { mutableStateOf<ConnectionInfo?>(null) }
    var deleting by remember { mutableStateOf<ConnectionInfo?>(null) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var refresh by remember { mutableIntStateOf(0) }
    fun runAction(action: () -> Unit) {
        if (busy) return
        busy = true
        error = null
        scope.launch {
            try {
                withContext(Dispatchers.IO) { action() }
                edit = null
                rows = withContext(Dispatchers.IO) { listConnections(path) }
            } catch (e: Exception) { error = failure(e) }
            finally { busy = false }
        }
    }
    LaunchedEffect(refresh) { runAction {} }
    fun back() {
        if (busy) return
        if (edit == null) exit() else { edit = null; error = null; refresh++ }
    }
    BackHandler { back() }
    Column(Modifier.fillMaxSize().background(Color(0xFFF2F9FA)).safeDrawingPadding().imePadding()
        .padding(horizontal = 16.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Row(Modifier.widthIn(max = 560.dp).fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            SidebarButton()
            TextButton(onClick = ::back, enabled = !busy) { Text("返回") }
            Text(when (edit?.revision) { null -> "API 连接"; 0L -> "新增连接"; else -> "编辑连接" },
                Modifier.weight(1f), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
            if (edit == null) TextButton(onClick = { refresh++ }, enabled = !busy) { Text("刷新") }
        }
        if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        error?.let { Text(it, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(8.dp)) }
        val current = edit
        if (current != null) {
            ConnectionEditor(path, current, busy) { info, secret, clear ->
                runAction {
                    ProviderKey(secret.takeIf { it.isNotEmpty() }?.toByteArray()).use { key ->
                        saveConnection(path, info, clear, secret.isNotEmpty(), key)
                    }
                }
            }
        } else {
            LazyColumn(Modifier.widthIn(max = 560.dp).fillMaxWidth().weight(1f),
                contentPadding = PaddingValues(vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                item {
                    Button(onClick = { error = null; edit = newConnection() }, enabled = !busy,
                        modifier = Modifier.fillMaxWidth()) { Text("新增连接") }
                }
                if (rows.isEmpty() && !busy && error == null) item {
                    Text("还没有 API 连接", style = MaterialTheme.typography.titleMedium)
                    Text("填写服务地址和密钥即可保存到本机。保存时不会向服务商发起请求。")
                }
                items(rows, key = { it.id }) { row ->
                    Card(colors = CardDefaults.cardColors(containerColor = Color.White)) {
                        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            Text(row.name, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
                            Text(row.baseUrl, maxLines = 3)
                            Text(row.protocol + " · ${row.timeoutSeconds} 秒", style = MaterialTheme.typography.bodyMedium)
                            Text(if (row.hasKey) "密钥已加密" else "未设置密钥", color = MaterialTheme.colorScheme.primary)
                            HorizontalDivider()
                            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                                TextButton(onClick = { runAction { saveConnection(path, row.copy(enabled = !row.enabled), false, false, ProviderKey()) } }, enabled = !busy) {
                                    Text(if (row.enabled) "停用" else "启用")
                                }
                                TextButton(onClick = { error = null; edit = row }, enabled = !busy) { Text("编辑") }
                                TextButton(onClick = { deleting = row }, enabled = !busy) { Text("删除", color = MaterialTheme.colorScheme.error) }
                            }
                        }
                    }
                }
            }
        }
    }
    deleting?.let { row ->
        AlertDialog(onDismissRequest = { deleting = null }, title = { Text("删除连接？") },
            text = { Text("将从本机移除“${row.name}”、密钥及此连接下的模型、参数和场景绑定。") },
            dismissButton = { TextButton(onClick = { deleting = null }) { Text("取消") } },
            confirmButton = { TextButton(onClick = {
                deleting = null
                runAction { deleteConnection(path, row.id, row.revision) }
            }) { Text("确认删除", color = MaterialTheme.colorScheme.error) } })
    }
}

@Composable
private fun ColumnScope.ConnectionEditor(path: String, original: ConnectionInfo, busy: Boolean,
                             save: (ConnectionInfo, String, Boolean) -> Unit) {
    var name by remember { mutableStateOf(original.name) }
    var address by remember { mutableStateOf(original.baseUrl) }
    var protocol by remember { mutableStateOf(original.protocol) }
    var timeout by remember { mutableStateOf(original.timeoutSeconds.toString()) }
    var enabled by remember { mutableStateOf(original.enabled) }
    var clear by remember { mutableStateOf(false) }
    // Never include a key in saved-instance state or the metadata snapshot.
    var secret by remember { mutableStateOf("") }
    var readable by remember { mutableStateOf<Boolean?>(null) }
    LaunchedEffect(original) {
        if (original.hasKey) readable = try {
            withContext(Dispatchers.IO) { checkConnectionKey(path, original, ProviderKey()) }
        } catch (e: CancellationException) { throw e } catch (_: Exception) { false }
    }
    val local = isLocalGateway(address) && protocol.trim() in listOf("openai-compatible", "openai")
    val base = if (local && address.trim() != original.baseUrl) WORKBUDDY_BASE else address.trim()
    val changed = base != original.baseUrl || protocol.trim() != original.protocol
    val seconds = timeout.toIntOrNull() ?: 0
    val tooLong = remember(secret) {
        val bytes = secret.toByteArray()
        try { bytes.size > 4096 } finally { bytes.fill(0) }
    }
    val field = Modifier.fillMaxWidth()
    Column(Modifier.widthIn(max = 560.dp).fillMaxWidth().weight(1f).verticalScroll(rememberScrollState())
        .padding(vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        OutlinedTextField(name, { name = it.take(80) }, field, enabled = !busy, singleLine = true, label = { Text("连接名称") })
        OutlinedTextField(address, { address = it }, field, enabled = !busy, singleLine = true,
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri), label = { Text("服务地址") }, placeholder = { Text("https://example.com/v1") })
        if (local) {
            Text("WorkBuddy 反代需要调用密钥。建议从同一台手机上的反代导出 WorkBuddy-AI.json，在「模型库」快捷导入。",
                style = MaterialTheme.typography.bodySmall)
            if (base != address.trim()) Text("将保存为 $base", color = MaterialTheme.colorScheme.primary)
        }
        OutlinedTextField(protocol, { protocol = it }, field, enabled = !busy, singleLine = true,
            label = { Text("协议") }, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Ascii))
        if (original.hasKey) {
            Text(when (readable) { null -> "正在检查密钥…"; true -> "密钥可用，留空保留"; false -> "无法解密，请重新输入或清除密钥。" },
                color = if (readable == false) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary)
            if (changed && !clear && secret.isEmpty()) Text("地址或协议已修改，请重新输入密钥或勾选清除。", color = MaterialTheme.colorScheme.error)
        }
        OutlinedTextField(secret, { secret = it }, field, enabled = !clear && !busy, singleLine = true,
            label = { Text(if (local) "API 调用密钥" else "API 密钥（可选）") }, visualTransformation = PasswordVisualTransformation(),
            keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Password))
        if (original.hasKey) Row(verticalAlignment = Alignment.CenterVertically) {
            Checkbox(clear, { clear = it; if (it) secret = "" }, enabled = !busy)
            Text("保存时清除密钥")
        }
        OutlinedTextField(timeout, { timeout = it }, field, enabled = !busy, singleLine = true, isError = seconds !in 1..600,
            label = { Text("超时秒数（1–600）") }, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number))
        Row(field, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
            Text("启用连接")
            Switch(enabled, { enabled = it }, enabled = !busy)
        }
        if (tooLong) Text("密钥长度不能超过 4096 字节", color = MaterialTheme.colorScheme.error)
        Button(onClick = {
            save(original.copy(name = name.trim(), baseUrl = base, protocol = protocol.trim(),
                timeoutSeconds = seconds.toUShort(), enabled = enabled), secret.trim(), clear)
        }, modifier = field, enabled = !busy && name.isNotBlank() && address.isNotBlank() && protocol.isNotBlank() &&
            seconds in 1..600 && !tooLong && !(original.hasKey && changed && !clear && secret.isBlank())) {
            Text("保存连接")
        }
    }
}
