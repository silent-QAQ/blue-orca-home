package com.blueorca.home

import android.content.Context
import android.content.Intent
import android.content.ActivityNotFoundException
import android.content.pm.PackageInfo
import android.content.pm.PackageManager
import android.os.SystemClock
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import android.os.Build
import androidx.core.content.FileProvider
import org.json.JSONObject
import java.io.File
import java.io.ByteArrayOutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest

internal data class GithubReleaseUpdate(
    val tag: String,
    val versionCode: Long,
    val versionName: String,
    val size: Long,
    val sha256: String,
    val downloadUrl: String,
)

internal data class GithubApkArtifact(
    val tag: String,
    val fileName: String,
    val size: Long,
    val sha256: String,
    val downloadUrl: String,
)

internal object GithubUpdate {
    private const val API = "https://api.github.com/repos/silent-QAQ/blue-orca-home/releases/latest"
    private const val APK_NAME = "blue-orca-home-android.apk"
    private const val MAX_APK_MIB = 900L
    private const val MAX_APK = MAX_APK_MIB * 1024 * 1024
    internal fun validUpdateSize(bytes: Long) = bytes in 1..MAX_APK
    private const val REPO = "https://github.com/silent-QAQ/blue-orca-home/releases/"
    private const val SAMPLE = 256 * 1024
    private const val PROBE_MS = 5000L
    private data class Route(val name: String, val prefix: String = "", val stripScheme: Boolean = false) {
        fun address(url: String) = prefix + if (stripScheme) url.removePrefix("https://") else url
    }
    private val official = Route("GitHub 官方")
    private val routes = listOf(official) + listOf(
        "gh-proxy.com", "ghfast.top", "ghproxy.net", "gh-proxy.org", "fastgit.cc", "gh.monlor.com",
    ).map { Route(it, "https://$it/") } + Route("api.gitproxy.dev", "https://api.gitproxy.dev/", stripScheme = true)
    val mirrorCount = routes.size - 1
    val sampleBudgetBytes = SAMPLE.toLong() * routes.size
    // Official termux/termux-app v0.118.3 release sizes and github-debug_sha256sums.
    private val pinned = listOf(
        Triple("termux-app_v0.118.3+github-debug_universal.apk", 117775723L, "7600078440c3c34ef050bc009b00fc3215cb87ec4a449e01a696f74cf4249db2"),
        Triple("termux-app_v0.118.3+github-debug_arm64-v8a.apk", 35106607L, "72fdb596045116bf5ba1b5bdf5b26fddb9acc0bd074ad9f2da9eb0ae85e83a4e"),
        Triple("termux-app_v0.118.3+github-debug_armeabi-v7a.apk", 32250911L, "89416397b70f9ff67a0044e8abe6ef82487cd48fcf543e2d23e02688cc541cf0"),
        Triple("termux-app_v0.118.3+github-debug_x86_64.apk", 35189933L, "3550e61f4d9eb49b712fd1bd9519dc37085a4d8eb597c57a340f0a64859b7144"),
        Triple("termux-app_v0.118.3+github-debug_x86.apk", 34345191L, "b6a980ac2fbda1c61edc7be389ce69da9a90af8444d27164b5e20b7a22442570"),
    )
    fun latestTermuxFallback(abis: List<String>) = latestTermuxAsset("v0.118.3",
        pinned.map { it.first to it.second }, pinned.joinToString("\n") { "${it.third}  ${it.first}" }, abis)

    val routeNames = routes.map { it.name }
    fun orderRoutes(rates: Map<String, Long>, preferred: String?, retryUnmeasured: Boolean): List<String> {
        val ranked = routeNames.filter { (rates[it] ?: 0L) > 0L }.sortedByDescending { rates[it] }
        return (listOfNotNull(preferred?.takeIf { it in routeNames }) + ranked + official.name +
            (if (retryUnmeasured) routeNames else emptyList())).distinct()
    }

    fun currentVersion(context: Context): Long {
        val info = context.packageManager.getPackageInfo(context.packageName, 0)
        return if (Build.VERSION.SDK_INT >= 28) info.longVersionCode else @Suppress("DEPRECATION") info.versionCode.toLong()
    }

    // Only GitHub supplies trusted release metadata. Its release attachment also works
    // when the public API quota is exhausted on a shared network.
    fun latest(): GithubReleaseUpdate {
        val raw = try { readText(API, 1_000_000) } catch (_: java.io.IOException) {
            val meta = JSONObject(readText(REPO + "latest/download/update.json", 16_384))
            require(meta.getString("packageName") == "com.blueorca.home" && meta.getString("apk") == APK_NAME) { "更新清单不匹配" }
            val tag = "v${meta.getString("versionName")}-build${meta.getLong("versionCode")}"
            // The small update manifest has no size; retrieve it from GitHub itself.
            val url = releaseUrl(tag)
            val size = open(url, MAX_APK, head = true).let { c ->
                try { c.contentLengthLong } finally { c.disconnect() }
            }
            return release(tag, size, meta.getString("sha256"), url)
        }
        val root = JSONObject(raw)
        val apk = root.getJSONArray("assets").let { assets ->
            (0 until assets.length()).map { assets.getJSONObject(it) }.firstOrNull { it.optString("name") == APK_NAME }
        } ?: error("最新发布没有 Android 安装包")
        return release(root.getString("tag_name"), apk.getLong("size"), apk.optString("digest").removePrefix("sha256:"),
            apk.getString("browser_download_url"))
    }

    private fun releaseUrl(tag: String): String {
        require(tag.matches(Regex("v[0-9A-Za-z._+-]{1,80}-build[1-9][0-9]{0,9}"))) { "发布标签格式不正确" }
        return "${REPO}download/$tag/$APK_NAME"
    }

    private fun release(tag: String, size: Long, hash: String, url: String): GithubReleaseUpdate {
        require(url == releaseUrl(tag)) { "发布包地址与 GitHub 版本不匹配" }
        require(validUpdateSize(size)) { "APK 大小无效或超过 $MAX_APK_MIB MiB" }
        require(hash.matches(Regex("[0-9A-Fa-f]{64}"))) { "未收到有效的 SHA-256" }
        return GithubReleaseUpdate(tag, requireNotNull(parseBuildCode(tag)), tag.removePrefix("v").substringBefore("-build"),
            size, hash.lowercase(), url)
    }

    fun parseBuildCode(tag: String): Long? =
        Regex("-build([1-9][0-9]{0,9})$").find(tag)?.groupValues?.get(1)?.toLongOrNull()

    fun latestTermuxAsset(
        tag: String,
        files: List<Pair<String, Long>>,
        checksums: String,
        supportedAbis: List<String>,
    ): GithubApkArtifact {
        require(tag.matches(Regex("v[0-9A-Za-z._+-]{1,80}"))) { "Termux 发布标签格式不正确" }
        val names = supportedAbis.filter { it in setOf("arm64-v8a", "armeabi-v7a", "x86_64", "x86") }
            .map { "termux-app_${tag}+github-debug_${it}.apk" } + "termux-app_${tag}+github-debug_universal.apk"
        val byName = files.toMap()
        val selected = names.firstNotNullOfOrNull { name -> byName[name]?.takeIf { it in 1..(256L * 1024 * 1024) }?.let { name to it } }
            ?: error("Termux 发布没有适合此设备的 APK")
        val escaped = Regex.escape(selected.first)
        val match = Regex("(?m)^([0-9a-fA-F]{64})\\s+\\*?$escaped\\r?$").find(checksums)
            ?: error("Termux 校验文件中没有匹配此设备的 APK")
        val encodedName = java.net.URLEncoder.encode(selected.first, "UTF-8").replace("+", "%20")
        return GithubApkArtifact(tag, selected.first, selected.second, match.groupValues[1].lowercase(),
            "https://github.com/termux/termux-app/releases/download/$tag/$encodedName")
    }

    private suspend fun measure(route: Route, url: String, size: Long, magic: ByteArray): Long {
        val count = minOf(size, SAMPLE.toLong()).toInt()
        val start = SystemClock.elapsedRealtime()
        val c = open(route.address(url), size, sample = count, deadline = start + PROBE_MS)
        try {
            validateResponse(c, size, count)
            val data = ByteArray(count)
            c.inputStream.use { input ->
                var n = 0
                while (n < count) {
                    currentCoroutineContext().ensureActive()
                    check(SystemClock.elapsedRealtime() - start < PROBE_MS) { "测速超时" }
                    val got = input.read(data, n, count - n)
                    check(got > 0) { "测速数据不完整" }
                    n += got
                }
            }
            check(data.take(magic.size) == magic.toList()) { "下载源返回了错误的文件格式" }
            val elapsed = SystemClock.elapsedRealtime() - start
            return if (elapsed <= PROBE_MS) count * 1000L / elapsed.coerceAtLeast(1) else 0L
        } finally { c.disconnect() }
    }

    private suspend fun probe(url: String, size: Long, version: String, magic: ByteArray, report: (UpdateState) -> Unit): Map<String, Long> = coroutineScope {
        val results = mutableMapOf<String, Long>()
        report(UpdateState("正在测速 0/${routes.size}", version, probing = true))
        routes.map { route ->
            async(Dispatchers.IO) {
                val speed = try { measure(route, url, size, magic) }
                    catch (e: CancellationException) { throw e }
                    catch (_: Exception) { 0L }
                synchronized(results) {
                    results[route.name] = speed
                    report(UpdateState("正在测速 ${results.size}/${routes.size}", version,
                        rates = results.toMap(), probing = true))
                }
            }
        }.awaitAll()
        results.toMap()
    }

    suspend fun downloadAndVerify(context: Context, update: GithubReleaseUpdate, accelerate: Boolean,
                                  report: (UpdateState) -> Unit): File {
        require(update.versionCode > currentVersion(context)) { "发布版本没有高于当前版本" }
        return downloadApk(context, update.downloadUrl, update.size, update.sha256,
            "${update.versionName} · 构建 ${update.versionCode}", APK_NAME, accelerate, report) {
            verifyPackage(context, it, update.versionCode)
        }
    }

    internal suspend fun downloadApk(context: Context, url: String, size: Long, hash: String,
                                     version: String, fileName: String, accelerate: Boolean,
                                     report: (UpdateState) -> Unit, preferred: String? = null, verify: (File) -> Unit): File {
        require(validUpdateSize(size) && hash.matches(Regex("[0-9a-f]{64}"))) { "安装包校验信息无效" }
        require(fileName in setOf(APK_NAME, "termux-app.apk"))
        val dir = File(context.filesDir, "updates").apply { mkdirs() }
        require(dir.isDirectory && !dir.isSymbolicLinkCompat()) { "下载目录不可用" }
        return downloadVerified(url, size, hash, version, File(dir, fileName), accelerate,
            byteArrayOf(80, 75, 3, 4), report, preferred, fileName == "termux-app.apk", verify)
    }

    internal suspend fun downloadRootfs(url: String, size: Long, hash: String, title: String,
                                       output: File, accelerate: Boolean, report: (UpdateState) -> Unit) =
        downloadVerified(url, size, hash, title, output, accelerate,
            byteArrayOf(0xfd.toByte(), 0x37, 0x7a, 0x58, 0x5a, 0), report, null, true) { }

    private suspend fun downloadVerified(url: String, size: Long, hash: String, version: String,
                                         output: File, accelerate: Boolean, magic: ByteArray,
                                         report: (UpdateState) -> Unit, preferred: String?,
                                         retryUnmeasured: Boolean, verify: (File) -> Unit): File {
        val rates = if (accelerate) probe(url, size, version, magic, report) else emptyMap()
        val candidates = if (accelerate) orderRoutes(rates, preferred, retryUnmeasured)
            .map { name -> routes.first { it.name == name } } else listOf(official)
        val failed = mutableListOf<String>()
        val temp = File.createTempFile("download-", ".part", output.parentFile)
        try {
            for ((index, route) in candidates.withIndex()) {
                currentCoroutineContext().ensureActive()
                val title = if (index == 0) "正在下载 · ${route.name}" else "上一线路失败，切换至 ${route.name}（${index+1}/${candidates.size}）"
                val active = UpdateState(title, version, total = size, rates = rates, selected = route.name, failed = failed.toList())
                report(active)
                try {
                    download(route.address(url), temp, size) { bytes, speed ->
                        report(active.copy(bytes = bytes, rate = speed))
                    }
                    report(active.copy(message = "正在校验 SHA-256", bytes = size))
                    require(sha256(temp) == hash) { "文件 SHA-256 不匹配" }
                } catch (e: CancellationException) { throw e }
                catch (e: Exception) {
                    currentCoroutineContext().ensureActive()
                    failed.add(route.name)
                    report(active.copy(failed = failed.toList()))
                    if (index == candidates.lastIndex) throw e
                    continue
                }
                currentCoroutineContext().ensureActive()
                report(active.copy(message = "正在验证文件", bytes = size))
                verify(temp)
                currentCoroutineContext().ensureActive()
                check(temp.renameTo(output)) { "无法保存已验证的文件" }
                return output
            }
            error("下载失败")
        } finally { temp.delete() }
    }

    fun launchInstaller(context: Context, apk: File) {
        if (!context.packageManager.canRequestPackageInstalls()) {
            context.startActivity(Intent(android.provider.Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                android.net.Uri.parse("package:${context.packageName}")).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            return
        }
        val uri = FileProvider.getUriForFile(context, "${context.packageName}.updates", apk)
        try { context.startActivity(Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(uri, "application/vnd.android.package-archive")
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
        }) } catch (_: ActivityNotFoundException) { error("系统找不到 APK 安装器") }
    }

    internal fun readText(url: String, limit: Int, deadline: Long = 0L): String {
        val c = open(url, limit.toLong(), deadline = deadline)
        try {
            val bytes = ByteArrayOutputStream()
            c.inputStream.use { input ->
                val buffer = ByteArray(16 * 1024)
                while (true) {
                    if (deadline > 0 && SystemClock.elapsedRealtime() >= deadline) throw java.net.SocketTimeoutException()
                    val count = input.read(buffer)
                    if (count < 0) break
                    require(bytes.size() + count <= limit) { "GitHub 发布信息超过大小限制" }
                    bytes.write(buffer, 0, count)
                }
            }
            return bytes.toString(Charsets.UTF_8.name())
        } finally { c.disconnect() }
    }

    private fun open(address: String, limit: Long, sample: Int = 0, head: Boolean = false,
                     deadline: Long = 0L): HttpURLConnection {
        var url = URL(address)
        repeat(6) {
            require(url.protocol == "https" && url.userInfo == null) { "拒绝不安全的更新地址" }
            val c = url.openConnection() as HttpURLConnection
            var keep = false
            try {
                c.instanceFollowRedirects = false
                c.useCaches = false
                val probeTimeout = if (deadline > 0L) {
                    val remaining = deadline - SystemClock.elapsedRealtime()
                    check(remaining > 0) { "测速超时" }
                    minOf(remaining, 2500L).toInt()
                } else null
                c.connectTimeout = probeTimeout ?: 10000
                c.readTimeout = probeTimeout ?: 15000
                c.setRequestProperty("User-Agent", "Blue-Orca-Home-Android")
                c.setRequestProperty("Accept-Encoding", "identity")
                c.setRequestProperty("Accept", if (url.host == "api.github.com") "application/vnd.github+json" else "*/*")
                if (head) c.requestMethod = "HEAD"
                if (sample > 0) c.setRequestProperty("Range", "bytes=0-${sample-1}")
                val code = c.responseCode
                if (code in listOf(301,302,303,307,308)) {
                    url = URL(url, c.getHeaderField("Location") ?: error("缺少更新跳转地址"))
                } else {
                    if (code != 200 && !(sample > 0 && code == 206)) throw java.io.IOException("下载服务返回 HTTP $code")
                    require(c.contentLengthLong <= limit) { "更新响应超过大小限制" }
                    keep = true
                    return c
                }
            } finally { if (!keep) c.disconnect() }
        }
        throw java.io.IOException("更新地址跳转次数过多")
    }

    private fun validateResponse(c: HttpURLConnection, expected: Long, sample: Int = 0) {
        require(c.contentType?.startsWith("text/", ignoreCase = true) != true) { "下载源未返回预期文件" }
        val partial = c.responseCode == 206
        if (partial) require(sample > 0 && c.getHeaderField("Content-Range") == "bytes 0-${sample-1}/$expected") { "测速范围错误" }
        val length = if (partial) sample.toLong() else expected
        require(c.contentLengthLong == -1L || c.contentLengthLong == length) { "响应大小不匹配" }
    }

    private suspend fun download(address: String, output: File, expected: Long, progress: (Long, Long) -> Unit) {
        val c = open(address, expected)
        try {
            validateResponse(c, expected)
            c.inputStream.use { input ->
                output.outputStream().use { target ->
                    val buffer = ByteArray(64 * 1024)
                    var total = 0L
                    var previous = 0L
                    var last = SystemClock.elapsedRealtime()
                    while (true) {
                        currentCoroutineContext().ensureActive()
                        val count = input.read(buffer)
                        if (count < 0) break
                        total += count
                        require(total <= expected) { "下载超过声明大小" }
                        target.write(buffer, 0, count)
                        val now = SystemClock.elapsedRealtime()
                        if (now - last >= 400 || total == expected) {
                            progress(total, (total-previous)*1000/(now-last).coerceAtLeast(1))
                            previous = total
                            last = now
                        }
                    }
                    check(total == expected) { "文件下载不完整" }
                }
            }
        } finally { c.disconnect() }
    }

    private fun sha256(file: File): String {
        val digest = MessageDigest.getInstance("SHA-256")
        file.inputStream().use { input ->
            val buffer = ByteArray(64 * 1024)
            while (true) {
                val count = input.read(buffer)
                if (count < 0) break
                digest.update(buffer, 0, count)
            }
        }
        return digest.digest().joinToString("") { "%02x".format(it.toInt() and 0xff) }
    }

    @Suppress("DEPRECATION")
    private fun verifyPackage(context: Context, file: File, expectedCode: Long) {
        val flags = if (Build.VERSION.SDK_INT >= 28) PackageManager.GET_SIGNING_CERTIFICATES else PackageManager.GET_SIGNATURES
        val archive = context.packageManager.getPackageArchiveInfo(file.absolutePath, flags)
            ?: error("APK 无法解析")
        require(archive.packageName == context.packageName) { "更新包不是大肥鱼之家" }
        val code = if (Build.VERSION.SDK_INT >= 28) archive.longVersionCode else archive.versionCode.toLong()
        require(code == expectedCode && code > currentVersion(context)) { "APK 版本与发布信息不匹配" }
        val installed = context.packageManager.getPackageInfo(context.packageName, flags)
        val oldCerts = certificates(installed)
        val newCerts = certificates(archive)
        require(oldCerts.isNotEmpty() && oldCerts == newCerts) { "APK 签名与已安装版本不一致，拒绝更新" }
    }

    @Suppress("DEPRECATION")
    private fun certificates(info: PackageInfo): Set<String> {
        val signatures = if (Build.VERSION.SDK_INT >= 28) {
            info.signingInfo?.apkContentsSigners?.toList().orEmpty()
        } else info.signatures?.toList().orEmpty()
        val digest = MessageDigest.getInstance("SHA-256")
        return signatures.map { signature ->
            digest.digest(signature.toByteArray()).joinToString("") { byte -> "%02x".format(byte.toInt() and 0xff) }
        }.toSet()
    }

    private fun File.isSymbolicLinkCompat(): Boolean = try {
        android.system.Os.lstat(absolutePath).let { (it.st_mode and android.system.OsConstants.S_IFMT) == android.system.OsConstants.S_IFLNK }
    } catch (_: Exception) { false }
}

internal data class UpdateState(
    val message: String = "", val version: String = "", val bytes: Long = 0, val total: Long = 0,
    val rate: Long = 0, val busy: Boolean = true, val cancelling: Boolean = false, val apk: File? = null,
    val rates: Map<String, Long> = emptyMap(), val probing: Boolean = false,
    val selected: String = "", val failed: List<String> = emptyList()
)

// Process owner: leaving Settings only detaches the observer, never the transfer or its file.
internal object UpdateDownload {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val current = MutableStateFlow(UpdateState(busy = false))
    val state = current.asStateFlow()
    private var job: Job? = null

    fun start(app: Context, accelerate: Boolean) {
        if (current.value.busy) return
        val saved = current.value.takeIf { it.apk?.isFile == true }
        current.value = UpdateState("正在查询 GitHub 最新发布…")
        job = scope.launch {
            try {
                val update = withContext(Dispatchers.IO) { GithubUpdate.latest() }
                app.getSharedPreferences("github_updates", Context.MODE_PRIVATE).edit()
                    .putLong("last_check", System.currentTimeMillis()).apply()
                val version = "${update.versionName} · 构建 ${update.versionCode}"
                if (update.versionCode <= GithubUpdate.currentVersion(app)) {
                    current.value = UpdateState("当前已是最新版本", version, busy = false)
                    return@launch
                }
                val file = withContext(Dispatchers.IO) {
                    GithubUpdate.downloadAndVerify(app, update, accelerate) { value ->
                        current.update { if (it.cancelling) it else value }
                    }
                }
                current.value = UpdateState("更新包验证通过", version, update.size, update.size, busy = false, apk = file)
            } catch (_: CancellationException) {
                current.value = saved ?: UpdateState("已取消更新", busy = false)
            } catch (e: Exception) {
                val reason = when (e) {
                    is java.net.SocketTimeoutException -> "连接超时，请换个网络后重试。"
                    is java.net.UnknownHostException -> "无法连接下载源，请检查网络。"
                    is IllegalArgumentException, is IllegalStateException -> e.message?.take(120) ?: "请重试。"
                    else -> "请检查网络及剩余存储空间后重试。"
                }
                current.value = (saved ?: UpdateState(busy = false)).copy(message = "本次更新失败：$reason")
            }
        }
    }

    fun cancel() {
        if (!current.value.busy) return
        current.update { it.copy(cancelling = true, message = "正在取消…", rate = 0) }
        job?.cancel()
    }
}
