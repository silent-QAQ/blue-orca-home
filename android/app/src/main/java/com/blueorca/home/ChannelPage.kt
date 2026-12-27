package com.blueorca.home

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

private fun channelIds(raw: String) = JSONArray(raw.split(Regex("[，,\\s]+")).filter(String::isNotEmpty))

@Composable
internal fun ChannelPage(home: HomeRuntime, back: () -> Unit) {
    BackHandler { back() }
    val scope = rememberCoroutineScope()
    val snapshot = home.channelSnapshot
    var issue by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var reverse by remember { mutableStateOf(false) }
    var endpoint by remember { mutableStateOf("ws://127.0.0.1:3001") }
    var port by remember { mutableStateOf("6199") }
    // Credentials never enter the Android instance-state bundle.
    var token by remember { mutableStateOf("") }
    var users by remember { mutableStateOf("") }
    var groups by remember { mutableStateOf("") }
    var groupNames by remember { mutableStateOf("") }
    var replyGroups by remember { mutableStateOf(false) }
    var voiceReplies by remember { mutableStateOf(false) }
    val running = snapshot.optBoolean("running")
    val connected = snapshot.optBoolean("connected")

    fun submit(request: JSONObject) {
        if (busy) return
        busy = true
        issue = ""
        scope.launch {
            try {
                home.channel(request)
                token = ""
            } catch (e: CancellationException) {
                throw e
            } catch (e: IllegalStateException) {
                issue = e.message ?: "渠道操作失败"
            } catch (_: Exception) {
                issue = "暂时无法访问渠道"
            } finally {
                busy = false
            }
        }
    }

    LaunchedEffect(home) { submit(chatRequest("channel_status")) }

    Column(Modifier.fillMaxSize().imePadding().padding(horizontal = 16.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            SidebarButton()
            TextButton(onClick = back) { Text("返回") }
            Text("OneBot v11", Modifier.weight(1f), style = MaterialTheme.typography.titleLarge)
            TextButton(enabled = !busy, onClick = { submit(JSONObject().put("op", "channel_status")) }) { Text("刷新") }
        }
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(bottom = 28.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Card(Modifier.fillMaxWidth()) {
                Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    val mode = if (snapshot.optString("mode") == "reverse") "反向" else "正向"
                    Text(when {
                        connected -> "$mode · 已连接机器人 ${snapshot.optString("botId")}"
                        running -> "$mode · 等待连接"
                        else -> "已停止"
                    }, style = MaterialTheme.typography.titleMedium)
                    snapshot.optString("error").takeIf(String::isNotBlank)?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                    if (running) {
                        Text(if (snapshot.optBoolean("voiceReplies")) "回复方式 · 语音" else "回复方式 · 文字")
                        Text(if (home.serviceTasks() and BackgroundTask.Channel.bit != 0)
                            "切到后台时继续运行。退出应用后需手动启动渠道。"
                        else "离开应用时将停止渠道。可在设置的后台运行与隐私中开启后台渠道。")
                        OutlinedButton(enabled = !busy, onClick = { submit(JSONObject().put("op", "channel_stop")) }) { Text("停止渠道") }
                    }
                }
            }
            if (issue.isNotBlank()) Text(issue, color = MaterialTheme.colorScheme.error)
            if (!running) {
                Text("需自备 OneBot v11 服务。启动后，白名单内的消息会交给当前模型并自动回复。留空的名单不接收消息。")
                Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    FilterChip(selected = !reverse, onClick = { reverse = false }, label = { Text("正向连接") })
                    FilterChip(selected = reverse, onClick = { reverse = true }, label = { Text("反向监听") })
                }
                if (reverse) {
                    OutlinedTextField(port, { port = it.take(5) }, Modifier.fillMaxWidth(), singleLine = true,
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number), label = { Text("本机监听端口") })
                    Text("反向地址 ws://127.0.0.1:$port/ws，仅允许本机连接。")
                } else {
                    OutlinedTextField(endpoint, { endpoint = it }, Modifier.fillMaxWidth(), singleLine = true,
                        label = { Text("本机 ws 或远程 wss 地址") })
                }
                OutlinedTextField(token, { token = it }, Modifier.fillMaxWidth(), singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
                    visualTransformation = PasswordVisualTransformation(), label = { Text("访问令牌，仅本次运行有效") })
                OutlinedTextField(users, { users = it }, Modifier.fillMaxWidth(), label = { Text("私聊白名单，逗号分隔") })
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("回复白名单群内的 @ 消息", Modifier.weight(1f))
                    Switch(checked = replyGroups, onCheckedChange = { replyGroups = it })
                }
                if (replyGroups) OutlinedTextField(groups, { groups = it }, Modifier.fillMaxWidth(), label = { Text("群号白名单，逗号分隔") })
                if (replyGroups) OutlinedTextField(groupNames, { groupNames = it }, Modifier.fillMaxWidth(),
                    label = { Text("点名称呼（选填，逗号分隔）") })
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("本次启动使用语音回复", Modifier.weight(1f))
                    Switch(checked = voiceReplies, enabled = !busy, onCheckedChange = { voiceReplies = it })
                }
                if (voiceReplies) Text("每条回复会交给已绑定的语音合成模型，可能产生费用。合成失败时不投递。仅当协议端明确拒绝语音时，才改发一次文字。更换语音模型后需要重启渠道。")
                Button(enabled = !busy && token.isNotBlank() && snapshot.has("running"), modifier = Modifier.fillMaxWidth(), onClick = {
                    submit(JSONObject().put("op", "channel_start").put("voiceReplies", voiceReplies).put("mode", if (reverse) "reverse" else "forward")
                        .put("wsUrl", endpoint.trim()).put("listenPort", port.toIntOrNull() ?: 0).put("accessToken", token)
                        .put("allowedUsers", channelIds(users)).put("replyGroups", replyGroups).put("groupAllowList", channelIds(groups))
                        .put("groupMentionNames", org.json.JSONArray(if (replyGroups)
                            groupNames.split(',', '，').map { it.trim() }.filter { it.isNotEmpty() } else emptyList<String>())))
                    voiceReplies = false
                }) { Text("启动渠道") }
            }
            HorizontalDivider()
            Text("最近回执", style = MaterialTheme.typography.titleMedium)
            val rows = snapshot.optJSONArray("receipts") ?: JSONArray()
            if (rows.length() == 0) Text("暂无投递记录")
            for (i in 0 until rows.length()) {
                val row = rows.optJSONObject(i) ?: continue
                val id = row.optLong("deliveryId")
                Row(verticalAlignment = Alignment.CenterVertically) {
                    val status = when (row.optString("status")) {
                        "sent" -> "已送达"
                        "generated_failure" -> "生成失败"
                        "delivery_failure" -> "投递失败"
                        "uncertain" -> "结果未知"
                        "pending" -> "处理中"
                        else -> row.optString("status")
                    }
                    Text("#$id · $status · ${row.optString("reason")}", Modifier.weight(1f))
                    if (row.optBoolean("retryable")) TextButton(enabled = !busy, onClick = {
                        submit(JSONObject().put("op", "channel_retry").put("deliveryId", id))
                    }) { Text("仅重发") }
                }
            }
        }
    }
}
