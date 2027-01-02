package com.blueorca.home

import android.content.Context
import android.system.Os
import java.io.File
import java.net.URL
import java.security.MessageDigest
import java.util.zip.ZipFile
import javax.net.ssl.HttpsURLConnection
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow

internal object EmbeddedLinux {
    private const val version = "python311-v1"
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var job: Job? = null
    val status = MutableStateFlow("")
    val busy = MutableStateFlow(false)
    fun home(app: Context) = app.filesDir.resolve("linux-home")
    fun root(app: Context) = app.noBackupFilesDir.resolve(version)
    fun ready(app: Context) = root(app).resolve("ready").isFile && root(app).resolve("bin/python").canExecute()
    fun env(app: Context, prefix: File = root(app)): Map<String, String> = mapOf(
        "HOME" to home(app).apply { mkdirs() }.path, "TERM" to "xterm-256color",
        "TMPDIR" to app.cacheDir.path, "PREFIX" to prefix.path, "LANG" to "C.UTF-8",
        "PATH" to "${prefix.path}/bin:/system/bin:/system/xbin", "SSL_CERT_DIR" to "/system/etc/security/cacerts"
    )

    suspend fun download(url: String, hash: String, archive: File, step: String, max: Int = 5000000) {
        val connection = URL(url).openConnection() as HttpsURLConnection
        connection.connectTimeout = 12000
        connection.readTimeout = 15000
        connection.instanceFollowRedirects = max > 5000000
        val digest = MessageDigest.getInstance("SHA-256")
        try {
            check(connection.responseCode == 200) { "$step · HTTP ${connection.responseCode}" }
            connection.inputStream.buffered().use { input ->
                archive.outputStream().use { out ->
                    val buf = ByteArray(65536)
                    var count = 0
                    while (true) {
                        currentCoroutineContext().ensureActive()
                        val read = input.read(buf)
                        if (read < 0) break
                        count += read
                        check(count <= max) { "资源超出大小限制" }
                        digest.update(buf, 0, read)
                        out.write(buf, 0, read)
                        if (max > 5000000) Distro.status.value = "$step · ${count / 1048576} MiB" else status.value = "$step · ${count / 1024} KiB"
                    }
                }
            }
            check(digest.digest().joinToString("") { "%02x".format(it) } == hash) { "$step 校验失败" }
        } finally { connection.disconnect() }
    }

    private suspend fun extract(archive: File, dir: File, prefix: String, pkg: String) {
        ZipFile(archive).use { zip ->
            for (entry in zip.entries()) {
                currentCoroutineContext().ensureActive()
                if (entry.isDirectory || !entry.name.startsWith(prefix)) continue
                val name = entry.name.removePrefix(prefix)
                if (pkg.isNotEmpty() && !name.startsWith("$pkg/") && name !in listOf("COPYING", "LICENSE.txt")) continue
                val file = dir.resolve(name)
                check(file.canonicalPath.startsWith(dir.canonicalPath + "/"))
                file.parentFile?.mkdirs()
                zip.getInputStream(entry).use { input -> file.outputStream().use { input.copyTo(it) } }
            }
        }
    }

    private fun prepareLinks(app: Context, stage: File): File {
        fun link(target: File, dest: File) {
            val tmp = File(dest.path + ".new")
            tmp.delete()
            Os.symlink(target.path, tmp.path)
            Os.rename(tmp.path, dest.path)
        }
        val lib = stage.resolve("lib/python3.11")
        val native = File(app.applicationInfo.nativeLibraryDir)
        val bin = stage.resolve("bin").apply { mkdirs() }
        val dyn = lib.resolve("lib-dynload").apply { mkdirs() }
        for (file in native.listFiles().orEmpty()) if (file.name.startsWith("liborca_py_")) {
            link(file, dyn.resolve(file.name.removePrefix("liborca_py_")))
        }
        for (name in listOf("python", "python3", "git")) {
            link(native.resolve("liborca_python.so"), bin.resolve(name))
        }
        for (name in listOf("orca-linux-bridge.py", "orca-bili.py")) {
            app.assets.open(name).use { input -> bin.resolve(name).outputStream().use { input.copyTo(it) } }
        }
        return bin
    }

    fun refresh(app: Context) {
        val dir = root(app)
        if (dir.resolve("ready").isFile && !ready(app)) runCatching { prepareLinks(app, dir) }
            .onFailure { status.value = "请重新初始化内置环境" }
    }

    fun cancel() { job?.cancel() }
    fun install(app: Context) {
        if (!busy.compareAndSet(false, true)) return
        status.value = "准备内置环境…"
        job = scope.launch(start = CoroutineStart.ATOMIC) {
            val stage = app.noBackupFilesDir.resolve("$version.tmp")
            try {
                stage.deleteRecursively()
                check(stage.mkdirs())
                val lib = stage.resolve("lib/python3.11")
                val site = lib.resolve("site-packages")
                val archive = stage.resolve("download.zip")
                download("https://repo.maven.apache.org/maven2/com/chaquo/python/target/3.11.17-0/target-3.11.17-0-stdlib.zip",
                    "860d5684cfb30cb4b7ff71dd3ba3f9b352e7a91a7329552e1be7ca87a4ae4cf5", archive, "1/3 Python 标准库")
                extract(archive, lib, "", "")
                download("https://codeload.github.com/jelmer/dulwich/zip/refs/tags/dulwich-0.22.8",
                    "d1b66a542f022f5d4baa26bba176638a2bc644ffd8bc5f87cf0ebee9d72781c7", archive, "2/3 Git 工具")
                extract(archive, site, "dulwich-dulwich-0.22.8/", "dulwich")
                download("https://codeload.github.com/urllib3/urllib3/zip/refs/tags/2.6.3",
                    "dfdfd4779e600ee96f173f05c985903f6ad244ecbc64a4abf57e4b32493c8d8e", archive, "3/3 HTTP 库")
                extract(archive, site, "urllib3-2.6.3/src/", "urllib3")
                ZipFile(archive).use { z -> z.getInputStream(z.getEntry("urllib3-2.6.3/LICENSE.txt")).use { input ->
                    site.resolve("urllib3/LICENSE.txt").outputStream().use { input.copyTo(it) }
                } }
                site.resolve("urllib3/_version.py").writeText("__version__ = '2.6.3'\n")
                archive.delete()
                val bin = prepareLinks(app, stage)
                status.value = "验证 Python 和 Git…"
                val probe = stage.resolve("probe").apply { mkdirs() }
                for (args in listOf(listOf("python", "-c", "import ssl, json, subprocess, sqlite3, dulwich.cli"), listOf("git", "init"))) {
                    ensureActive()
                    val cmd = ProcessBuilder(listOf(bin.resolve(args.first()).path) + args.drop(1)).directory(probe)
                    cmd.environment().apply { clear(); putAll(env(app, stage)) }
                    val log = stage.resolve("check.log")
                    val child = cmd.redirectErrorStream(true).redirectOutput(log).start()
                    try {
                        withTimeout(20000) { while (child.isAlive) delay(100) }
                        check(child.exitValue() == 0) { log.readText().takeLast(300) }
                    } finally { if (child.isAlive) child.destroyForcibly() }
                    log.delete()
                }
                check(probe.resolve(".git").isDirectory) { "Git 初始化测试未通过" }
                probe.deleteRecursively()
                ensureActive()
                stage.resolve("ready").writeText(version)
                val dest = root(app)
                if (dest.exists()) {
                    // APK updates move native libraries. Refresh only links, preserving installed packages.
                    for (sub in listOf("bin", "lib/python3.11/lib-dynload")) {
                        for (link in stage.resolve(sub).listFiles().orEmpty()) {
                            Os.rename(link.path, dest.resolve(sub).resolve(link.name).path)
                        }
                    }
                } else check(stage.renameTo(dest)) { "无法保存环境" }
                status.value = "验证成功 · 新建会话即可使用"
            } catch (e: CancellationException) { status.value = if (e is TimeoutCancellationException) "自检超时" else "已取消" }
            catch (e: Exception) { status.value = "初始化失败：${e.message ?: e.javaClass.simpleName}" }
            finally { stage.deleteRecursively(); busy.value = false }
        }
    }
}
