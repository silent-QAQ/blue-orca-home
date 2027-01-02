package com.blueorca.home

import android.content.Context
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.*
import org.json.JSONObject
import java.net.URL
import java.time.Instant
import java.util.UUID
import javax.net.ssl.HttpsURLConnection

private class TownHeadlessClient(private val origin: String) {
    private var access = ""
    private var refresh = ""
    private fun session(data: JSONObject) {
        access = data.getString("access_token")
        refresh = data.getString("refresh_token")
    }
    private class Rejected(val status: Int, val code: String) : Exception()
    private suspend fun request(path: String, body: JSONObject? = null): JSONObject = withContext(Dispatchers.IO) {
        val c = URL(origin + path).openConnection() as HttpsURLConnection
        c.instanceFollowRedirects = false
        c.connectTimeout = 8000
        c.readTimeout = 8000
        try {
            if (access.isNotEmpty()) c.setRequestProperty("Authorization", "Bearer $access")
            if (body != null) {
                c.requestMethod = "POST"
                c.doOutput = true
                c.setRequestProperty("Content-Type", "application/json")
                c.outputStream.use { it.write(body.toString().toByteArray(Charsets.UTF_8)) }
            }
            val status = c.responseCode
            if (status !in 200..299) {
                val code = c.errorStream?.bufferedReader()?.use { it.readLine()?.take(2048) }
                    ?.let { runCatching { JSONObject(it).optJSONObject("error")?.optString("code") }.getOrNull() }
                throw Rejected(status, code?.takeIf { it.matches(Regex("[A-Za-z_]{1,64}")) } ?: "UNAVAILABLE")
            }
            JSONObject(c.inputStream.bufferedReader().use { it.readText() })
        } finally { c.disconnect() }
    }
    suspend fun login(key: String) = session(request("/api/v1/auth/agent-login", JSONObject().put("key", key)))
    private suspend fun game(path: String, body: JSONObject? = null): JSONObject {
        try { return request("/api/v2/$path", body) }
        catch (e: Rejected) {
            if (e.status != 401 || refresh.isEmpty()) throw e
            session(request("/api/v1/auth/refresh", JSONObject().put("refresh_token", refresh)))
            return request("/api/v2/$path", body)
        }
    }
    private suspend fun act(state: JSONObject, epoch: Long, kind: String, args: JSONObject): String {
        val id = UUID.randomUUID().toString()
        game("game/action", JSONObject().put("key", id).put("type", kind)
            .put("expected_version", state.getLong("revision")).put("args", args.put("control_epoch", epoch)))
        return id
    }
    // Bounded local collection. This runner never spends, transfers items, or reads chat.
    suspend fun collect(item: String, onStatus: (String) -> Unit, record: suspend (String, String, String) -> Unit) {
        var owned = false
        var boundEpoch = 0L
        var renewed = 0L
        var submitted = false
        repeat(600) {
            val view = game("game/control")
            val lease = view.getJSONObject("control")
            val epoch = lease.getLong("epoch")
            val granted = lease.optString("mode") == "agent" && lease.optBoolean("lease_active") &&
                lease.optString("client_id") == view.getString("client_id")
            if (!granted || (owned && epoch != boundEpoch)) {
                if (owned) { onStatus("已停止：真人已接管或授权已变更"); return }
                onStatus("等待授权。请先停止此页的其他 Agent，在网页的控制权页面授权当前 Agent。")
                delay(2500)
                return@repeat
            }
            owned = true
            boundEpoch = epoch
            val state = game("game/state")
            if (android.os.SystemClock.elapsedRealtime() - renewed >= 20_000 || renewed == 0L) {
                act(state, epoch, "control.renew", JSONObject().put("reason", "内置 Agent：在附近采集"))
                renewed = android.os.SystemClock.elapsedRealtime()
            }
            if (!state.isNull("work")) {
                onStatus("等待现场工作完成")
                delay(1800)
                return@repeat
            }
            if (submitted) { onStatus("本次采集已结束，请查看背包"); return }
            val loc = state.getJSONObject("location")
            val world = loc.getString("world_id")
            require(world.matches(Regex("[a-z0-9_-]{1,48}")))
            val x = loc.getInt("x")
            val y = loc.getInt("y")
            val chunks = mutableMapOf<Pair<Int, Int>, JSONObject>()
            val adjacent = listOf(x+1 to y, x-1 to y, x to y+1, x to y-1)
            for ((nx, ny) in adjacent) {
                if (nx !in -5000..4999 || ny !in -5000..4999) continue
                val cx = (nx + 5000)/120
                val cy = (ny + 5000)/120
                val chunk = chunks[cx to cy] ?: game("worlds/$world/chunks/$cx/$cy?view_epoch=${state.getLong("view_epoch")}")
                    .also { chunks[cx to cy] = it }
                val nodes = chunk.getJSONArray("decorations")
                for (i in 0 until nodes.length()) {
                    val node = nodes.getJSONObject(i)
                    if (node.optInt("x") != nx || node.optInt("y") != ny || node.optString("item") != item || node.optBoolean("working")) continue
                    val id = act(state, epoch, "work.gather", JSONObject().put("x", nx).put("y", ny).put("generation", node.get("generation")))
                    record(view.getString("resident_id"), world, id)
                    submitted = true
                    onStatus("已提交采集，等待服务端结算")
                    delay(1500)
                    return@repeat
                }
            }
            onStatus("相邻格没有该资源。请在网页中走到资源旁再试。")
            return
        }
        onStatus("本次运行已到时间上限")
    }
}

private fun townLog(context: Context) = context.filesDir.resolve("town-agent/memory.jsonl")
private suspend fun appendTownMemory(context: Context, origin: String, resident: String, world: String, item: String, id: String) = withContext(Dispatchers.IO) {
    val file = townLog(context)
    check(file.parentFile!!.mkdirs() || file.parentFile!!.isDirectory)
    file.appendText(JSONObject().put("origin", origin).put("resident", resident).put("world", world)
        .put("item", item).put("action", "work.gather").put("index", id).put("timestamp", Instant.now().toString()).toString() + "\n")
}

internal class TownRunner {
    var status by mutableStateOf("")
    var job by mutableStateOf<Job?>(null)
    var revision by mutableIntStateOf(0)
    fun stop() { job?.cancel(); status = "已停止" }
}

@Composable
internal fun TownHeadlessPane(origin: String, runner: TownRunner, scope: CoroutineScope, openChatMemory: () -> Unit) {
    val context = LocalContext.current
    var secret by remember { mutableStateOf("") }
    var item by remember { mutableStateOf("wood") }
    var details by remember { mutableStateOf<JSONObject?>(null) }
    var rows by remember { mutableStateOf(emptyList<JSONObject>()) }
    suspend fun reload() {
        rows = withContext(Dispatchers.IO) {
            val log = townLog(context)
            if (!log.isFile) emptyList() else log.useLines { lines ->
                val latest = ArrayDeque<JSONObject>()
                lines.forEach { line ->
                    val entry = runCatching { JSONObject(line) }.getOrNull()
                    if (entry != null && entry.optString("origin") == origin) {
                        if (latest.size == 100) latest.removeFirst()
                        latest.addLast(entry)
                    }
                }
                latest.toList().asReversed()
            }
        }
    }
    LaunchedEffect(origin, runner.revision) { reload() }
    val items = mapOf("wood" to "木材", "stone" to "石头", "herb" to "草药", "iron_ore" to "铁矿")
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text("小镇无头采集", style = MaterialTheme.typography.titleLarge)
        Text("在小镇网页创建专用 Agent 密钥，授予采集权限。启动后需在同账号网页授权。切换到小镇网页时继续运行；离开社交页会停止客户端；已提交的采集由服务器结算。")
        OutlinedTextField(secret, { secret = it }, label = { Text("小镇 Agent 密钥") }, modifier = Modifier.fillMaxWidth(),
            singleLine = true, visualTransformation = PasswordVisualTransformation(), enabled = runner.job == null)
        Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            items.forEach { (id, label) -> FilterChip(selected = item == id, onClick = { item = id }, label = { Text(label) }, enabled = runner.job == null) }
        }
        Row {
            Button(enabled = secret.isNotBlank() && runner.job == null, onClick = {
                val credential = secret.trim()
                val chosen = item
                secret = ""
                runner.job = scope.launch {
                    try {
                        val client = TownHeadlessClient(origin)
                        runner.status = "正在连接"
                        client.login(credential)
                        client.collect(chosen, { runner.status = it }) { resident, world, id ->
                            appendTownMemory(context, origin, resident, world, chosen, id)
                            runner.revision++
                        }
                    } catch (e: CancellationException) { throw e }
                    catch (_: Exception) { runner.status = "本次操作未能确认完成。请核对 Agent 密钥、采集权限和网页任务状态。" }
                    finally { runner.job = null }
                }
            }) { Text("启动") }
            TextButton(enabled = runner.job != null, onClick = runner::stop) { Text("停止") }
        }
        if (runner.status.isNotEmpty()) Text(runner.status)
        HorizontalDivider()
        Text("小镇记忆摘要", style = MaterialTheme.typography.titleMedium)
        Text("仅显示此服务器最近 100 条本机采集提交。不会读取聊天内容或写入聊天记忆。")
        rows.groupBy { it.optString("timestamp").take(10) }.forEach { (day, records) ->
            val counts = records.groupingBy { items[it.optString("item")] ?: "资源" }.eachCount()
            Text("$day · " + counts.entries.joinToString("、") { "${it.key} ${it.value} 次" })
            records.forEach { row -> TextButton(onClick = { details = row }) { Text("查看记录 ${row.optString("index").take(8)}") } }
        }
        if (rows.isEmpty()) Text("暂无小镇采集记录")
        TextButton(onClick = openChatMemory) { Text("打开聊天记忆（独立页面）") }
    }
    details?.let { entry ->
        AlertDialog(onDismissRequest = { details = null }, title = { Text("小镇完整记录") },
            text = { Text(entry.toString(2)) }, confirmButton = { TextButton(onClick = { details = null }) { Text("关闭") } })
    }
}
