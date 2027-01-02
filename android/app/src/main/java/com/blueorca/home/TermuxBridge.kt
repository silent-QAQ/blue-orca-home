package com.blueorca.home

import android.app.PendingIntent
import android.content.*
import android.content.pm.PackageManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import kotlinx.coroutines.*
import org.json.JSONObject
import java.util.UUID

private const val RUN_PERMISSION = "com.termux.permission.RUN_COMMAND"
private const val PREFIX = "/data/data/com.termux/files/usr"
private const val BRIDGE = "/data/data/com.termux/files/home/.local/bin/orca-linux-bridge"

private const val INSTALL = """import json, sys, os, tempfile, pathlib
root = pathlib.Path.home() / '.local/bin'
root.mkdir(parents=True, exist_ok=True)
payload = json.loads(sys.stdin.readline())
for name in ('orca-dsh.mjs', 'orca-linux-bridge', 'orca-bili.py'):
    with tempfile.NamedTemporaryFile(dir=root, delete=False) as tmp:
        tmp.write(payload[name].encode())
    os.replace(tmp.name, root / name)
print('桥接已安装，请配置工具后连接。')"""

internal object LinuxTools {
    lateinit var app: OrcaApplication
    // Approval lasts only for this app process and this exact configuration.
    data class Connection(val raw: String, val embedded: Boolean, val distro: String?)
    val catalog = kotlinx.coroutines.flow.MutableStateFlow<Connection?>(null)
    fun request(raw: String): String? = runCatching {
        val saved = catalog.value ?: return null
        if (!app.home.visible || !saved.embedded &&
            ContextCompat.checkSelfPermission(app, RUN_PERMISSION) != PackageManager.PERMISSION_GRANTED) return null
        val req = JSONObject(raw)
        if (req.getString("method") == "list_tools") return saved.raw
        val data = JSONObject(saved.raw)
        val tools = data.getJSONArray("tools")
        if (req.getString("method") != "call_tool" || req.getString("revision") != data.getString("revision") ||
            (0 until tools.length()).none { tools.getJSONObject(it).getString("name") == req.getString("name") }) return null
        runBlocking { if (saved.embedded) embeddedBridge(app, raw, saved.distro) else runTermuxBridge(app, raw) }.takeIf { catalog.value === saved }
    }.getOrNull()
}

@Composable
internal fun TermuxBridgePane(visible: Boolean) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val active by LinuxTools.catalog.collectAsState()
    var embedded by remember { mutableStateOf(active?.embedded ?: EmbeddedLinux.ready(context)) }
    var distro by remember { mutableStateOf(active?.distro) }
    var discovered by remember { mutableStateOf(active?.raw) }
    var tool by remember { mutableStateOf("") }
    var args by remember { mutableStateOf("{}") }
    var result by remember { mutableStateOf("") }
    var job by remember { mutableStateOf<Job?>(null) }
    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        result = if (granted) "已授权，请再次点击刚才的操作。" else "未授权。请确认已安装并打开过 Termux，在应用权限中允许运行命令。"
    }
    fun launch(method: String) {
        if (!embedded && ContextCompat.checkSelfPermission(context, RUN_PERMISSION) != PackageManager.PERMISSION_GRANTED) {
            permission.launch(RUN_PERMISSION)
            return
        }
        job = scope.launch task@{
            result = "正在等待工具响应…"
            try {
                if (method != "call_tool") {
                    LinuxTools.catalog.value = null
                    discovered = null
                }
                val request = JSONObject().put("method", method)
                if (method == "install") {
                    fun asset(name: String) = context.assets.open(name).bufferedReader().use { it.readText() }
                    request.put("orca-linux-bridge", asset("orca-linux-bridge.py")).put("orca-dsh.mjs", asset("orca-dsh.mjs"))
                        .put("orca-bili.py", asset("orca-bili.py"))
                } else if (method == "call_tool") {
                    require(args.toByteArray().size <= 16_384) { "参数不能超过 16 KiB" }
                    request.put("name", tool.trim()).put("args", JSONObject(args))
                }
                val output = if (embedded) embeddedBridge(context.applicationContext, request.toString(), distro)
                    else runTermuxBridge(context.applicationContext, request.toString(), method == "install")
                result = output
                if (method == "list_tools") {
                    val response = JSONObject(output)
                    val data = response.optJSONObject("result")
                        ?: throw IllegalStateException(response.optString("error", "工具桥接未返回目录"))
                    val items = data.getJSONArray("tools")
                    require(data.getString("revision").matches(Regex("[0-9a-f]{64}"))) { "请更新桥接脚本" }
                    require(items.length() in 1..32) { "未找到允许的工具，请检查配置。" }
                    for (index in 0 until items.length()) {
                        val spec = items.getJSONObject(index)
                        require(spec.getString("name").matches(Regex("[a-zA-Z0-9_.-]{1,128}")) &&
                            spec.getJSONObject("inputSchema").optString("type") == "object") { "工具名称或参数格式不支持" }
                    }
                    discovered = data.toString()
                    result = "连接成功，选择工具可手动试用。"
                }
            } catch (_: TimeoutCancellationException) { result = "工具未及时返回，请检查桥接配置。" }
            catch (e: CancellationException) { throw e }
            catch (e: Exception) { result = e.message ?: "桥接调用失败" }
            finally { job = null }
        }
    }
    val ready = visible && job == null
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        ChatCard {
            Text("Linux 工具桥接", style = MaterialTheme.typography.titleLarge)
            ChatChoice("工具环境", distro ?: (if (embedded) "local" else "external"),
                listOf("local" to "内置 Python", "external" to "外部 Termux") + Distro.titles.filterKeys { Distro.supported(it) }.map { it.key to "${it.value} · B 站助手" }, ready) { selected ->
                LinuxTools.catalog.value = null
                discovered = null
                embedded = selected != "external"
                distro = selected.takeIf { it in Distro.titles }
                result = ""
                tool = ""
                args = "{}"
            }
            if (distro != null) {
                Text("先在发行版页面安装系统和工具，再连接。可在对应 Bash 使用 bili auth login 登录。")
            } else if (embedded) {
                Text("先在命令行页初始化。仅配置可信 MCP 服务，服务以大肥鱼的应用权限运行。")
                Text("在 ~/.config/orca-linux-bridge.json 设置 argv 和 allow。下方示例需要先在主目录放置 server.py。")
                androidx.compose.foundation.text.selection.SelectionContainer {
                    Text("""{"argv":["${EmbeddedLinux.root(context)}/bin/python","${EmbeddedLinux.home(context)}/server.py"],"allow":["search"]}""")
                }
                Text("内置 B 站助手请切换至对应发行版。")
            } else {
                Text("在 Termux 中安装 python、coreutils；使用 DeepSeek Harness 插件还需 nodejs-lts。将 ~/.termux/termux.properties 中的 allow-external-apps 设为 true 后执行 termux-reload-settings。")
                OutlinedButton(onClick = { launch("install") }, enabled = ready) { Text("安装或更新内置桥接脚本") }
                Text("在 ~/.config/orca-linux-bridge.json 配置 MCP 服务或 Harness 工具插件。连接时会以 Termux 的权限加载插件，请只配置可信文件。")
                androidx.compose.foundation.text.selection.SelectionContainer {
                    Text("""Harness 示例：
{"plugins":[{"path":"~/plugins/greet.ts"}],"allow":["greet"]}
    MCP 示例：
{"argv":["/绝对路径/服务","--stdio"],"allow":["search"]}
    B 站完整命令（先执行 python -m pip install bili-agent==1.4.0 typer==0.24.1）：
{"argv":["/data/data/com.termux/files/usr/bin/python","/data/data/com.termux/files/home/.local/bin/orca-bili.py","--mcp","--check-ready"],"allow":["bili_catalog","bili_run","bili_job"]}""")
                }
                Text("B 站工具支持扫码登录、视频阅读、消息、评论私信、动态、投稿和数据查询。先查命令目录，再提交任务并查询进度。任务在 Termux 中继续运行，停止等待不会撤销发布。登录二维码和视频画面路径属于 Termux，需在 Termux 中打开。")
                TextButton(onClick = {
                    runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, android.net.Uri.parse("https://github.com/silent-QAQ/blue-orca-home/blob/main/docs/linux-tool-bridge.md"))) }
                        .onFailure { result = "无法打开浏览器" }
                }) { Text("查看安装指南") }
            }
            OutlinedButton(onClick = { launch("list_tools") }, enabled = ready) { Text("连接并列出工具") }
            discovered?.let { raw ->
                val items = JSONObject(raw).getJSONArray("tools")
                for (index in 0 until items.length()) {
                    val item = items.getJSONObject(index)
                    val name = item.getString("name")
                    TextButton(onClick = { tool = name }, enabled = ready) { Text(name + " · " + item.optString("description").take(160)) }
                }
            }
            Row(verticalAlignment = androidx.compose.ui.Alignment.CenterVertically) {
                Text("聊天和 Agent 可调用以上工具", Modifier.weight(1f))
                Switch(active != null, { LinuxTools.catalog.value = if (it) discovered?.let { raw -> LinuxTools.Connection(raw, embedded, distro) } else null }, enabled = ready && discovered != null)
            }
            Text("仅本次应用运行、主界面在前台时有效。模型支持简单参数工具，复杂参数可手动调用。工具说明和执行结果会发送给模型。设置中的工具权限关闭时不可用；按需确认会展示参数，完全允许时自动执行，B 站 bili_run 仍需逐次确认。")
            OutlinedTextField(tool, { tool = it.take(128) }, Modifier.fillMaxWidth(), label = { Text("工具名称") }, singleLine = true)
            OutlinedTextField(args, { args = it }, Modifier.fillMaxWidth(), label = { Text("参数（JSON 对象）") })
            Button(onClick = { launch("call_tool") }, enabled = ready && tool.isNotBlank()) { Text("手动调用") }
            if (job != null) TextButton(onClick = { job?.cancel(); result = "已停止等待结果" }) { Text("停止等待") }
            if (result.isNotBlank()) ChatPlainText(result)
        }
    }
}

private suspend fun runTermuxBridge(app: Context, request: String, install: Boolean = false): String = withTimeout(35_000) {
    val reply = CompletableDeferred<String>()
    val action = app.packageName + ".TERMUX_RESULT." + UUID.randomUUID()
    val receiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (intent.action != action) return
            val data = intent.getBundleExtra("result")
            val output = data?.getString("stdout").orEmpty()
            val code = data?.getInt("exitCode", -1)
            if (code == 0 && output.isNotBlank()) reply.complete(output)
            else reply.completeExceptionally(IllegalStateException(data?.getString("errmsg")?.take(500)
                ?: "桥接未返回结果，请检查 Termux 中的安装和配置（退出码 ${code ?: -1}）"))
        }
    }
    ContextCompat.registerReceiver(app, receiver, IntentFilter(action), ContextCompat.RECEIVER_NOT_EXPORTED)
    var pending: PendingIntent? = null
    try {
        val callback = PendingIntent.getBroadcast(app, 0, Intent(action).setPackage(app.packageName),
            PendingIntent.FLAG_ONE_SHOT or PendingIntent.FLAG_MUTABLE)
        pending = callback
        val prefix = "com.termux.RUN_COMMAND_"
        val command = if (install) arrayOf("-c", INSTALL) else arrayOf(BRIDGE)
        val intent = Intent("com.termux.RUN_COMMAND").setClassName("com.termux", "com.termux.app.RunCommandService")
            .putExtra(prefix + "PATH", "$PREFIX/bin/timeout")
            .putExtra(prefix + "ARGUMENTS", arrayOf("-k", "2s", "30s", "$PREFIX/bin/python", *command))
            .putExtra(prefix + "STDIN", request + "\n")
            .putExtra(prefix + "BACKGROUND", true)
            .putExtra(prefix + "PENDING_INTENT", callback)
        check(app.startForegroundService(intent) != null) { "找不到 Termux 命令服务" }
        reply.await()
    } finally {
        pending?.cancel()
        app.unregisterReceiver(receiver)
    }
}

internal suspend fun embeddedBridge(app: Context, request: String, distro: String?): String = withContext(Dispatchers.IO) {
    val cmd = if (distro != null) {
        check(Distro.tools(app,distro)) { "请先完成发行版工具安装" }
        val root = Distro.root(app, distro)
        val adapter = "/usr/local/bin/orca-bili.py"
        val source = app.assets.open("orca-bili.py").use { it.readBytes() }
        val installed = root.resolve(adapter.removePrefix("/"))
        if (!installed.isFile || !installed.readBytes().contentEquals(source)) {
            val staged = java.io.File.createTempFile("orca-bili-", ".py", installed.parentFile)
            try {
                staged.writeBytes(source)
                check(staged.renameTo(installed)) { "无法更新发行版的 B 站桥接脚本" }
            } finally { staged.delete() }
        }
        ProcessBuilder(Distro.command(app, root,
            listOf("/opt/bili/bin/python", "-I", adapter, "--check-ready"))).apply {
            environment().apply { clear(); putAll(Distro.env(app)) }
            directory(app.filesDir)
        }
    } else {
        check(EmbeddedLinux.ready(app)) { "请先在命令行页初始化内置环境" }
        val bin = EmbeddedLinux.root(app).resolve("bin")
        ProcessBuilder(bin.resolve("python").path, "-P", bin.resolve("orca-linux-bridge.py").path).apply {
            directory(EmbeddedLinux.home(app))
            environment().apply { clear(); putAll(EmbeddedLinux.env(app)) }
        }
    }
    cmd.redirectError(java.io.File("/dev/null"))
    val child = cmd.start()
    try {
        withTimeout(35000) {
            coroutineScope {
                val response = async(Dispatchers.IO) {
                    child.outputStream.bufferedWriter().use { it.write(request); it.newLine() }
                    val output = child.inputStream.bufferedReader().use { input ->
                        val text = StringBuilder()
                        while (true) {
                            val ch = input.read()
                            if (ch == -1 || ch == 10) break
                            check(text.length < 65536) { "工具返回过长" }
                            text.append(ch.toChar())
                        }
                        text.toString()
                    }
                    check(output.isNotBlank()) {
                        if (distro == null) "内置桥接未返回结果"
                        else "B 站助手未能启动。请在对应发行版的 Bash 运行 bili schema，或重新安装工具。"
                    }
                    output
                }
                try {
                    while (!response.isCompleted) delay(50)
                    response.await()
                } finally { if (child.isAlive && (distro == null || !response.isCompleted || response.isCancelled)) child.destroyForcibly() }
            }
        }
    } catch (e: Throwable) { child.destroyForcibly(); throw e }
}
