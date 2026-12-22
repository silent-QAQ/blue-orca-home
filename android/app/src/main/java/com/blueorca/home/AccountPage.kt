package com.blueorca.home

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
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
import kotlinx.coroutines.launch
import org.json.JSONObject

private data class AccountState(
    val loggedIn: Boolean = false,
    val username: String = "",
    val group: String = "",
    val quota: String = "",
    val hasKey: Boolean = false,
    val server: String = "",
    val selectedGroup: String = "",
)

private fun AccountState(json: JSONObject): AccountState {
    val user = json.optJSONObject("user") ?: JSONObject()
    return AccountState(
        loggedIn = json.optBoolean("logged_in"),
        username = user.string("username").ifBlank { user.string("display_name") },
        group = json.string("group").ifBlank { user.string("group") },
        quota = json.opt("quota")?.toString().orEmpty(),
        hasKey = json.optBoolean("has_key"),
        server = json.string("server"),
        selectedGroup = json.string("selected_group"),
    )
}

@Composable
internal fun AccountPage(path: String, exit: () -> Unit) {
    val scope = rememberCoroutineScope()
    var state by remember { mutableStateOf(AccountState()) }
    var username by remember { mutableStateOf("") }
    var password by remember { mutableStateOf("") }
    var email by remember { mutableStateOf("") }
    var registering by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var message by remember { mutableStateOf<String?>(null) }
    var issue by remember { mutableStateOf<String?>(null) }
    var confirmReset by remember { mutableStateOf(false) }
    var confirmLogout by remember { mutableStateOf(false) }
    var remoteModels by remember { mutableStateOf<List<String>?>(null) }
    var groups by remember { mutableStateOf<List<String>>(emptyList()) }

    fun run(op: String, extra: Map<String, Any?> = emptyMap(), after: (JSONObject) -> Unit = {}) {
        if (busy) return
        busy = true
        issue = null
        message = null
        scope.launch {
            try {
                val req = chatRequest(op, *extra.toList().toTypedArray())
                val result = JSONObject(orcaCall(path, req))
                after(result)
                state = AccountState(JSONObject(orcaCall(path, chatRequest("account_status"))))
            } catch (e: Exception) {
                issue = chatError(e)
            } finally {
                busy = false
            }
        }
    }
    fun reload() {
        if (busy) return
        busy = true
        issue = null
        scope.launch {
            try {
                state = AccountState(JSONObject(orcaCall(path, chatRequest("account_status"))))
                if (state.loggedIn) {
                    val rows = org.json.JSONArray(orcaCall(path, chatRequest("account_groups")))
                    groups = rows.let {
                        List(it.length()) { index -> it.optString(index) }
                    }
                } else groups = emptyList()
            } catch (e: Exception) {
                issue = chatError(e)
            } finally {
                busy = false
            }
        }
    }
    LaunchedEffect(path) { reload() }
    BackHandler { if (!busy) exit() }

    Column(Modifier.fillMaxSize().background(Color(0xFFF2F9FA)).safeDrawingPadding().imePadding()
        .padding(horizontal = 16.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Row(Modifier.widthIn(max = 560.dp).fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            SidebarButton()
            TextButton(onClick = exit, enabled = !busy) { Text("返回") }
            Text(AppPage.Account.title, Modifier.weight(1f), fontWeight = FontWeight.Bold,
                style = MaterialTheme.typography.titleLarge)
            TextButton(onClick = { remoteModels = null; reload() }, enabled = !busy) { Text("刷新") }
        }
        if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        Column(Modifier.widthIn(max = 560.dp).fillMaxWidth().weight(1f)
            .verticalScroll(rememberScrollState()).padding(vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)) {
            issue?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            message?.let { Text(it, color = MaterialTheme.colorScheme.primary) }
            if (state.loggedIn) {
                ChatCard {
                    Text("已连接大肥鱼中转站", fontWeight = FontWeight.Bold)
                    Text("与 ${state.server} 共用同一账号。登录凭据与 API 密钥仅加密保存在本机。",
                        color = chatMuted, style = MaterialTheme.typography.bodySmall)
                    Text("账号：${state.username}")
                    Text("分组：${state.group.ifBlank { "-" }}　额度：${state.quota.ifBlank { "-" }}")
                    if (groups.isNotEmpty()) {
                        ChatChoice("模型列表分组", state.selectedGroup, groups.map { it to it }, !busy) { group ->
                            run("account_select_group", mapOf("group" to group)) {
                                remoteModels = null
                                message = "已切换到 $group，导入 ${it.optInt("models_imported")} 个模型"
                            }
                        }
                        Text("此选项只筛选并同步模型列表。实际调用仍由 API 密钥所属分组决定。",
                            color = chatMuted, style = MaterialTheme.typography.bodySmall)
                    }
                    Text(if (state.hasKey) "API 密钥：已自动创建并启用" else "API 密钥：尚未创建",
                        color = if (state.hasKey) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.error)
                    HorizontalDivider(Modifier.padding(vertical = 4.dp))
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        FilledTonalButton(onClick = {
                            run("account_sync") { message = "已同步账号、密钥与 ${it.optInt("models_imported")} 个模型" }
                        }, enabled = !busy) { Text("同步账号与模型") }
                        TextButton(onClick = { confirmReset = true }, enabled = !busy) { Text("重建密钥") }
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        TextButton(onClick = {
                            run("account_api", mapOf("path" to "/api/user/models")) { result ->
                                remoteModels = result.optJSONArray("data")?.let { arr ->
                                    List(arr.length()) { i -> arr.optString(i) }
                                }
                            }
                        }, enabled = !busy) { Text("读取远端模型列表") }
                        TextButton(onClick = { confirmLogout = true }, enabled = !busy,
                            colors = ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.error)) {
                            Text("退出账号")
                        }
                    }
                    remoteModels?.let { models ->
                        HorizontalDivider(Modifier.padding(vertical = 4.dp))
                        Text("远端可用模型（${models.size}）", fontWeight = FontWeight.Bold)
                        if (models.isEmpty()) Text("暂无可用模型", color = chatMuted)
                        else models.forEach { Text("· $it", style = MaterialTheme.typography.bodySmall) }
                    }
                }
            } else {
                ChatCard {
                    Text("登录大肥鱼账号", fontWeight = FontWeight.Bold)
                    Text("使用 api.mcour.homes:26555 的账号直接登录。登录后将自动创建专属 API 密钥、配置模型连接并导入可用模型，无需手动填写密钥。",
                        color = chatMuted, style = MaterialTheme.typography.bodySmall)
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        FilterChip(registering, { registering = false; issue = null }, enabled = !busy,
                            label = { Text("登录") })
                        FilterChip(!registering, { registering = true; issue = null }, enabled = !busy,
                            label = { Text("注册并登录") })
                    }
                    OutlinedTextField(username, { username = it }, Modifier.fillMaxWidth(), enabled = !busy,
                        singleLine = true, label = { Text("用户名") })
                    OutlinedTextField(password, { password = it }, Modifier.fillMaxWidth(), enabled = !busy,
                        singleLine = true, visualTransformation = PasswordVisualTransformation(),
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
                        label = { Text("密码") })
                    if (registering) {
                        OutlinedTextField(email, { email = it }, Modifier.fillMaxWidth(), enabled = !busy,
                            singleLine = true, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Email),
                            label = { Text("邮箱（可选）") })
                    }
                    Button(onClick = {
                        if (username.isBlank() || password.isBlank()) { issue = "请输入用户名和密码"; return@Button }
                        run(if (registering) "account_register" else "account_login",
                            buildMap {
                                put("username", username.trim())
                                put("password", password)
                                if (registering && email.isNotBlank()) put("email", email.trim())
                            }) { result ->
                            password = ""
                            message = "登录成功，已自动创建密钥并导入 ${result.optInt("models_imported")} 个模型"
                        }
                    }, enabled = !busy, modifier = Modifier.fillMaxWidth()) {
                        Text(if (registering) "注册并自动配置" else "登录并自动配置")
                    }
                }
            }
        }
    }
    if (confirmReset) ChatConfirm("重建 API 密钥？", "将在大肥鱼中转站新建一把应用密钥，并替换本机保存的密钥。旧密钥仍保留在远端，可在网站中删除。",
        "确认重建", { confirmReset = false }) {
        confirmReset = false
        run("account_ensure_key", mapOf("force" to true)) { message = "已创建并保存新的 API 密钥" }
    }
    if (confirmLogout) ChatConfirm("退出大肥鱼账号？", "将清除本机登录凭据；已自动创建的 API 密钥和模型连接会保留，聊天仍可继续使用。",
        "确认退出", { confirmLogout = false }) {
        confirmLogout = false
        remoteModels = null
        run("account_logout") { message = "已退出账号" }
    }
}
