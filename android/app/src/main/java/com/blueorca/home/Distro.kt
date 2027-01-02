package com.blueorca.home

import android.content.Context
import android.net.ConnectivityManager
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import java.io.File
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow

internal object Distro {
    val titles = mapOf("debian" to "Debian 13", "ubuntu" to "Ubuntu 24.04 LTS")
    private val hashes = mapOf(
        "debian-aarch64" to "3834a11cbc6496935760bdc20cca7e2c25724d0cd8f5e4926da8fd5ca1857918",
        "debian-i686" to "a388a0531301b033ef5509ab6a50cc886f7f90e7ec9cac02569b45af1900229a",
        "debian-x86_64" to "4b8f33b80a10d734ff935e5934588572f860c0c38a68bf91db59af0580370716",
        "ubuntu-aarch64" to "81ac0fb0d16ded12ab11cede62f67b875ff56f9fa1aa9eb786415c3ec5c477d2",
        "ubuntu-x86_64" to "1680d024bf47d2414a36759af528ca3569a73b70682daa3d9693ba63157cb5a8"
    )
    private val sizes = mapOf("debian-aarch64" to 35409704L, "debian-i686" to 37812596L,
        "debian-x86_64" to 36728936L, "ubuntu-aarch64" to 25545644L, "ubuntu-x86_64" to 27629072L)
    val transfer = MutableStateFlow<UpdateState?>(null)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    val busy = MutableStateFlow(false)
    val status = MutableStateFlow("")
    private var job: Job? = null
    fun cancel() { job?.cancel() }
    fun root(app: Context, id: String) = app.noBackupFilesDir.resolve("rootfs-${titles.getValue(id).substringBefore(' ')}")
    fun ready(app: Context, id: String) = root(app, id).resolve(".orca-ready").isFile
    fun tools(app: Context, id: String) = ready(app,id) && root(app,id).resolve(".orca-tools").isFile
    private fun abi() = when (android.os.Build.SUPPORTED_ABIS.first()) {
        "arm64-v8a" -> "aarch64"
        "x86" -> "i686"
        else -> "x86_64"
    }
    fun supported(id: String) = hashes.containsKey("$id-${abi()}")
    @Synchronized fun env(app: Context): Map<String,String> {
        val native = app.applicationInfo.nativeLibraryDir
        val tmp = app.cacheDir.resolve("proot").apply { mkdirs() }
        val link = tmp.resolve("libtalloc.so.2")
        if (!link.exists()) {
            link.delete()
            android.system.Os.symlink("$native/libtalloc.so", link.path)
        }
        return mapOf("LD_LIBRARY_PATH" to "$native:$tmp", "PROOT_LOADER" to "$native/liborca_loader.so",
            "PROOT_TMP_DIR" to tmp.path, "TMPDIR" to tmp.path, "PATH" to "/system/bin", "TERM" to "xterm-256color")
    }
    fun command(app: Context, dir: File, args: List<String>) = listOf(
        "${app.applicationInfo.nativeLibraryDir}/liborca_proot.so", "--link2symlink", "-0", "-r", dir.path,
        "-b", "/dev", "-b", "/proc", "-b", "/sys", "-w", "/root", "/usr/bin/env", "-i",
        "HOME=/root", "USER=root", "LANG=C.UTF-8", "TERM=xterm-256color", "TMPDIR=/tmp",
        "PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin") + args

    private suspend fun execute(app: Context, cmd: List<String>, vars: Map<String,String>, title: String) {
        val builder = ProcessBuilder(cmd).directory(app.filesDir).redirectErrorStream(true)
        builder.environment().apply { clear(); putAll(vars) }
        val child = builder.start()
        child.outputStream.close()
        try {
            coroutineScope {
                val reader = launch(Dispatchers.IO) {
                    child.inputStream.bufferedReader().useLines { lines ->
                        lines.forEach { if (it.isNotBlank()) status.value = "$title · ${it.takeLast(240)}" }
                    }
                }
                try {
                    while (child.isAlive) delay(250)
                    reader.join()
                    check(child.exitValue() == 0) { "${status.value}（退出码 ${child.exitValue()}）" }
                } finally { if (child.isAlive) child.destroyForcibly() }
            }
        } finally { if (child.isAlive) child.destroyForcibly() }
    }

    private fun clean(stage: File) {
        if (!stage.exists()) return
        java.nio.file.Files.walk(stage.toPath()).use { paths ->
            paths.sorted(Comparator.reverseOrder()).forEach { java.nio.file.Files.deleteIfExists(it) }
        }
    }

    fun start(app: Context, id: String, accelerate: Boolean = true, initializeTools: Boolean = false) {
        if (!busy.compareAndSet(false,true)) return
        val title = titles.getValue(id)
        transfer.value = null
        status.value = "准备 $title"
        job = scope.launch(start = CoroutineStart.ATOMIC) {
            val dir = root(app,id)
            val archive = app.cacheDir.resolve("$id.tar.xz")
            val stage = app.noBackupFilesDir.resolve("$id-stage")
            val needsSystem = !ready(app, id)
            try {
                if (needsSystem && initializeTools && !EmbeddedLinux.ready(app)) {
                    status.value = "正在初始化内置 Python"
                    val startHere = !EmbeddedLinux.busy.value
                    if (startHere) EmbeddedLinux.install(app)
                    try {
                        while (EmbeddedLinux.busy.value) delay(150)
                    } catch (e: CancellationException) {
                        if (startHere) EmbeddedLinux.cancel()
                        throw e
                    }
                    check(EmbeddedLinux.ready(app)) { EmbeddedLinux.status.value }
                }
                if (needsSystem) {
                    check(EmbeddedLinux.ready(app)) { "请先初始化基础 Python" }
                    check(!dir.exists()) { "已有同名目录，请检查" }
                    check(app.filesDir.usableSpace > 1500L * 1048576) { "至少需要 1.5 GiB 可用空间" }
                    val arch = abi()
                    val tag = if (id == "debian") "v4.29.0" else "v4.17.3"
                    val name = if (id == "debian") "debian-trixie" else "ubuntu-noble"
                    GithubUpdate.downloadRootfs("https://github.com/termux/proot-distro/releases/download/$tag/$name-$arch-pd-$tag.tar.xz",
                        sizes.getValue("$id-$arch"), hashes.getValue("$id-$arch"), title, archive, accelerate) {
                        transfer.value = it
                    }
                    transfer.value = transfer.value?.copy(busy = false, probing = false, message = "镜像已下载并通过校验")
                    clean(stage)
                    check(stage.mkdirs())
                    val script = app.cacheDir.resolve("orca-distro.py")
                    app.assets.open(script.name).use { src -> script.outputStream().use { src.copyTo(it) } }
                    val manager = checkNotNull(app.getSystemService(ConnectivityManager::class.java))
                    val dns = manager.getLinkProperties(manager.activeNetwork)?.dnsServers.orEmpty().mapNotNull { it.hostAddress }
                    check(dns.isNotEmpty()) { "无法获取网络 DNS" }
                    status.value = "正在解压 $title"
                    execute(app, listOf(EmbeddedLinux.root(app).resolve("bin/python").path, "-P", script.path, archive.path, stage.path) + dns, EmbeddedLinux.env(app), title)
                    status.value = "验证 Bash 和 apt"
                    execute(app, command(app,stage,listOf("/bin/bash","-ec","apt --version && pkg --version")),env(app),title)
                    stage.resolve(".orca-ready").createNewFile()
                    check(stage.renameTo(dir)) { "无法保存系统" }
                    status.value = "$title 已就绪，请继续安装工具"
                }
                if (initializeTools || !needsSystem) {
                    status.value = "$title · 安装 Node.js、npm、Git、FFmpeg 和 B 站助手…"
                    app.assets.open("orca-bili.py").use { src -> dir.resolve("usr/local/bin/orca-bili.py").outputStream().use { src.copyTo(it) } }
                    execute(app,command(app,dir,listOf("/bin/bash","/usr/local/bin/orca-install")),env(app),title)
                    dir.resolve(".orca-tools").createNewFile()
                    status.value = "$title · 工具已验证，可在工具桥接选择 B 站助手"
                }
            } catch (e: CancellationException) { status.value = "已取消" }
            catch (e: Exception) { status.value = "$title 失败：${e.message}" }
            finally { transfer.value = transfer.value?.copy(busy = false, probing = false); archive.delete(); runCatching { clean(stage) }; busy.value = false }
        }
    }
}

@Composable
internal fun DistroPane(workspace: LinuxWorkspace) {
    val app = LocalContext.current.applicationContext
    val busy by Distro.busy.collectAsState()
    val status by Distro.status.collectAsState()
    val transfer by Distro.transfer.collectAsState()
    var accelerate by remember { mutableStateOf(true) }
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Text("先在命令行初始化基础环境。发行版独立存储，不需要外部 Termux。建议预留 4 GiB，安装时保持前台。")
        Row(verticalAlignment = androidx.compose.ui.Alignment.CenterVertically) {
            Text("测速并自动选择下载线路", Modifier.weight(1f))
            Switch(accelerate, { accelerate = it }, enabled = !busy)
        }
        if (status.isNotBlank()) Text(status)
        transfer?.let { DistroTransfer(it) }
        if (busy && transfer?.busy != true) LinearProgressIndicator(Modifier.fillMaxWidth())
        for ((id,title) in Distro.titles) ChatCard {
            Text(title, style = MaterialTheme.typography.titleLarge)
            val ready = Distro.ready(app,id)
            if (!Distro.supported(id)) Text("当前架构无此镜像") else {
                if (ready) {
                    Button(onClick = { workspace.sessions.createDistro(id); workspace.tab = LinuxTab.Terminal }) { Text("打开 Bash") }
                    Text("使用 apt 或 pkg 安装软件，软件名以发行版仓库为准。")
                }
                if (Distro.tools(app,id)) Text("已安装 Node.js、npm、Git、FFmpeg 和 bili")
                Button(enabled = !busy && (ready || EmbeddedLinux.ready(app)), onClick = { Distro.start(app,id,accelerate) }) {
                    Text(if (ready) "安装或修复 Node.js 与 B 站工具" else "下载并安装 $title")
                }
            }
        }
        if (busy) TextButton(onClick = Distro::cancel) { Text("停止安装") }
    }
}

@Composable
internal fun DistroTransfer(state: UpdateState) {
    Text(state.message)
    if (state.busy && state.total > 0) {
        val progress = (state.bytes.toFloat() / state.total).coerceIn(0f, 1f)
        LinearProgressIndicator(progress = { progress }, modifier = Modifier.fillMaxWidth())
        val eta = if (state.rate > 0 && state.bytes < state.total)
            " · 剩余约 ${(state.total - state.bytes + state.rate - 1) / state.rate} 秒" else ""
        Text("${(progress * 100).toInt()}% · ${updateSize(state.bytes)} / ${updateSize(state.total)}" +
            (if (state.rate > 0) " · ${updateSize(state.rate)}/s" else "") + eta)
    }
    if (state.probing || state.rates.isNotEmpty() || state.failed.isNotEmpty()) {
        GithubUpdate.routeNames.filter { state.probing || it in state.rates || it == state.selected }.forEach { name ->
            val speed = state.rates[name]
            val detail = when {
                name in state.failed -> "下载失败"
                speed == null && state.probing -> "测速中"
                speed == null || speed <= 0 -> "未测得速度"
                else -> "${updateSize(speed)}/s"
            }
            Text("$name · $detail" + if (name == state.selected && name !in state.failed) " · 已选" else "")
        }
    }
}
