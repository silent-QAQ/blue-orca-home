package com.blueorca.home

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

@Composable
internal fun SnowLumaPane(console: SnowLumaConsole, scope: CoroutineScope, visible: Boolean) {
    val page = console.page
    val ready = page is SnowPage.Overview
    val enabled = !console.busy
    LaunchedEffect(visible, ready) {
        if (visible && ready) {
            while (true) {
                delay(5000)
                if (console.error == null) console.refresh()
            }
        }
    }
    Column(Modifier.fillMaxSize()) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text("SnowLuma", Modifier.weight(1f), style = MaterialTheme.typography.titleLarge)
            if (page !is SnowPage.Login) {
                if (ready) TextButton({ scope.launch { console.refresh() } }, enabled = enabled) { Text("刷新") }
                TextButton({ scope.launch { console.logout() } }, enabled = enabled) { Text("退出登录") }
            }
        }
        if (!enabled) LinearProgressIndicator(Modifier.fillMaxWidth()) else Spacer(Modifier.height(4.dp))
        console.error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        console.notice?.let { Text(it, color = MaterialTheme.colorScheme.primary) }
        key(page::class) {
            LazyColumn(Modifier.fillMaxSize(), verticalArrangement = Arrangement.spacedBy(12.dp),
                contentPadding = PaddingValues(vertical = 12.dp)) {
                when (page) {
                    is SnowPage.Login -> item { SnowLogin(console, page, scope) }
                    is SnowPage.Consent -> {
                        item { Text("请阅读并确认以下协议", style = MaterialTheme.typography.titleMedium) }
                        items(page.texts) { Text(it, style = MaterialTheme.typography.bodyMedium) }
                        item {
                            Button({ scope.launch { console.accept() } }, enabled = enabled) {
                                Text("我已阅读并同意以上两份协议")
                            }
                        }
                    }
                    SnowPage.Password -> item { NewSnowPassword(console, scope) }
                    SnowPage.Retry -> item {
                        if (enabled) Button({ scope.launch { console.refresh() } }) { Text("重新读取") }
                    }
                    is SnowPage.Overview -> {
                        item {
                            Text("服务运行中  ·  127.0.0.1:${console.port}", color = MaterialTheme.colorScheme.primary)
                            Text("QQ 账号（${page.accounts.size}）", style = MaterialTheme.typography.titleMedium)
                            if (page.accounts.isEmpty()) Text("暂未加载 QQ 账号")
                        }
                        items(page.accounts) { account -> SnowAccountCard(account) }
                        item {
                            OutlinedButton({
                                if (console.logs == null) scope.launch { console.refresh(showLogs = true) }
                                else console.hideLogs()
                            }, enabled = enabled) { Text(if (console.logs == null) "查看最近日志" else "收起日志") }
                        }
                        console.logs?.let { logs ->
                            item { Text("最近 ${logs.size} 条 · 每 5 秒刷新", style = MaterialTheme.typography.labelLarge) }
                            items(logs) { Text(it, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall) }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun SnowLogin(console: SnowLumaConsole, page: SnowPage.Login, scope: CoroutineScope) {
    var password by remember(console.port) { mutableStateOf("") }
    var code by remember(console.port) { mutableStateOf("") }
    val enabled = !console.busy
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Text("连接本机已启动的 SnowLuma 管理服务。登录信息仅保留在本次应用会话中。")
        OutlinedTextField(console.port, console::editPort, Modifier.fillMaxWidth(), enabled = enabled,
            label = { Text("本机端口") }, prefix = { Text("127.0.0.1:") }, singleLine = true,
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number))
        SnowSecret("管理密码", password, enabled) { password = it }
        if (page.needsTotp) SnowSecret("二次验证码", code, enabled) { code = it }
        Button({
            val submitted = password
            val second = code
            scope.launch {
                console.login(submitted, second)
                if (console.page !is SnowPage.Login) password = ""
                code = ""
            }
        }, enabled = enabled && console.port.toIntOrNull() in 1..65535 && password.isNotEmpty() &&
            (!page.needsTotp || code.isNotBlank())) { Text(if (page.needsTotp) "验证并登录" else "登录") }
    }
}

@Composable
private fun NewSnowPassword(console: SnowLumaConsole, scope: CoroutineScope) {
    var old by remember { mutableStateOf("") }
    var new by remember { mutableStateOf("") }
    var repeat by remember { mutableStateOf("") }
    val enabled = !console.busy
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Text("请修改初始密码", style = MaterialTheme.typography.titleMedium)
        Text("至少 10 位，包含大小写字母和特殊符号，不能含空格。修改后所有管理会话都要重新登录。")
        SnowSecret("当前密码", old, enabled) { old = it }
        SnowSecret("新密码", new, enabled) { new = it }
        SnowSecret("确认新密码", repeat, enabled) { repeat = it }
        if (repeat.isNotEmpty() && repeat != new) Text("两次输入不一致", color = MaterialTheme.colorScheme.error)
        Button({ scope.launch { console.changePassword(old, new) } },
            enabled = enabled && old.isNotEmpty() && new.isNotEmpty() && new == repeat) { Text("修改密码") }
    }
}

@Composable
private fun SnowSecret(label: String, value: String, enabled: Boolean, change: (String) -> Unit) {
    OutlinedTextField(value, change, Modifier.fillMaxWidth(), label = { Text(label) }, enabled = enabled,
        singleLine = true, visualTransformation = PasswordVisualTransformation(),
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password))
}

@Composable
private fun SnowAccountCard(account: SnowAccount) {
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(account.nickname.ifBlank { "QQ" } + " · ${account.uin}", style = MaterialTheme.typography.titleMedium)
            val adapters = account.adapters
            if (adapters == null) Text("暂未获取 OneBot 状态")
            else if (adapters.isEmpty()) Text("未配置 OneBot 连接")
            else adapters.forEach { adapter ->
                val state = when (adapter.status) {
                    "ok" -> "正常"
                    "warn" -> "警告"
                    "down" -> "断开"
                    "disabled" -> "已停用"
                    "degraded" -> "部分异常"
                    else -> adapter.status
                }
                Text("${adapter.name} · ${adapter.kind} · $state")
                if (adapter.detail.isNotBlank()) Text(adapter.detail, style = MaterialTheme.typography.bodySmall)
            }
        }
    }
}
