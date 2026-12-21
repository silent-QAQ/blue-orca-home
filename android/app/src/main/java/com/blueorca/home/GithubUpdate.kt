package com.blueorca.home

import android.content.Context
import android.content.Intent
import android.content.pm.PackageInfo
import android.content.pm.PackageManager
import android.net.Uri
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

internal object GithubUpdate {
    private const val API = "https://api.github.com/repos/silent-QAQ/blue-orca-home/releases/latest"
    private const val APK_NAME = "blue-orca-home-android.apk"
    private const val MAX_APK = 160L * 1024 * 1024
    private const val MIRROR = "https://gh-proxy.com/"

    fun currentVersion(context: Context): Long {
        val info = context.packageManager.getPackageInfo(context.packageName, 0)
        return if (Build.VERSION.SDK_INT >= 28) info.longVersionCode else @Suppress("DEPRECATION") info.versionCode.toLong()
    }

    fun latest(accelerate: Boolean): GithubReleaseUpdate {
        val root = JSONObject(readText(API, 1_000_000, accelerate))
        val tag = root.optString("tag_name")
        val code = parseBuildCode(tag) ?: error("发布标签缺少 build 版本号")
        val assets = root.optJSONArray("assets") ?: error("发布包列表为空")
        val apk = (0 until assets.length()).map { assets.getJSONObject(it) }
            .firstOrNull { it.optString("name") == APK_NAME } ?: error("最新发布没有 Android 安装包")
        val digest = apk.optString("digest").removePrefix("sha256:").lowercase()
        val url = apk.optString("browser_download_url")
        val size = apk.optLong("size", -1)
        require(digest.matches(Regex("[0-9a-f]{64}"))) { "GitHub 未提供有效的 SHA-256" }
        require(size in 1..MAX_APK) { "APK 大小无效或超过 160 MiB" }
        require(url.startsWith("https://github.com/silent-QAQ/blue-orca-home/releases/download/")) {
            "发布包下载地址不属于目标仓库"
        }
        val versionName = tag.removePrefix("v").substringBefore("-build")
        return GithubReleaseUpdate(tag, code, versionName, size, digest, url)
    }

    fun parseBuildCode(tag: String): Long? =
        Regex("-build([1-9][0-9]{0,9})$").find(tag)?.groupValues?.get(1)?.toLongOrNull()

    fun downloadAndVerify(context: Context, update: GithubReleaseUpdate, accelerate: Boolean): File {
        require(update.versionCode > currentVersion(context)) { "发布版本没有高于当前版本" }
        val dir = File(context.filesDir, "updates").apply { mkdirs() }
        require(dir.isDirectory && !dir.isSymbolicLinkCompat()) { "更新目录不可用" }
        val temp = File.createTempFile("download-", ".part", dir)
        try {
            val candidates = if (accelerate) listOf(MIRROR + update.downloadUrl, update.downloadUrl)
                else listOf(update.downloadUrl)
            var last: Exception? = null
            for (candidate in candidates) {
                try {
                    download(candidate, temp, update.size)
                    val actual = sha256(temp)
                    require(actual == update.sha256) { "APK SHA-256 不匹配" }
                    verifyPackage(context, temp, update.versionCode)
                    val installed = File(dir, APK_NAME)
                    if (installed.exists()) installed.delete()
                    check(temp.renameTo(installed)) { "无法保存已验证的更新包" }
                    return installed
                } catch (e: Exception) {
                    last = e
                    temp.delete()
                    if (candidate != candidates.last()) {
                        // Retry with the official release URL after an accelerated route fails.
                        if (!temp.createNewFile()) error("无法创建更新临时文件")
                    }
                }
            }
            throw last ?: IllegalStateException("下载更新失败")
        } finally {
            temp.delete()
        }
    }

    fun launchInstaller(context: Context, apk: File) {
        require(context.packageManager.canRequestPackageInstalls()) { "请先允许大肥鱼之家安装本次更新" }
        val uri = FileProvider.getUriForFile(context, "${context.packageName}.updates", apk)
        context.startActivity(Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(uri, "application/vnd.android.package-archive")
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
        })
    }

    private fun readText(url: String, limit: Int, accelerate: Boolean): String {
        val choices = if (accelerate) listOf(url, MIRROR + url) else listOf(url)
        var last: Exception? = null
        for (choice in choices) try {
            val connection = open(choice, limit)
            try {
                val bytes = ByteArrayOutputStream()
                connection.inputStream.use { input ->
                    val buffer = ByteArray(16 * 1024)
                    while (true) {
                        val count = input.read(buffer)
                        if (count < 0) break
                        require(bytes.size() + count <= limit) { "GitHub 发布信息超过大小限制" }
                        bytes.write(buffer, 0, count)
                    }
                }
                return bytes.toString(Charsets.UTF_8.name())
            } finally { connection.disconnect() }
        } catch (e: Exception) { last = e }
        throw last ?: IllegalStateException("无法读取 GitHub 发布信息")
    }

    private fun open(address: String, limit: Int): HttpURLConnection {
        require(address.startsWith("https://")) { "拒绝非 HTTPS 更新地址" }
        val connection = URL(address).openConnection() as HttpURLConnection
        connection.instanceFollowRedirects = true
        connection.connectTimeout = 15_000
        connection.readTimeout = 30_000
        connection.setRequestProperty("User-Agent", "Blue-Orca-Home-Android")
        connection.setRequestProperty("Accept", "application/vnd.github+json")
        connection.connect()
        require(connection.url.protocol == "https") { "更新服务发生不安全跳转" }
        check(connection.responseCode in 200..299) { "GitHub 返回 HTTP ${connection.responseCode}" }
        val length = connection.getHeaderFieldLong("Content-Length", -1)
        require(length <= limit.toLong()) { "更新响应超过大小限制" }
        return connection
    }

    private fun download(address: String, output: File, expectedSize: Long) {
        val connection = open(address, MAX_APK.toInt())
        try {
            require(connection.getHeaderFieldLong("Content-Length", expectedSize) in 1..MAX_APK) { "APK 响应大小无效" }
            connection.inputStream.use { input ->
                output.outputStream().use { target ->
                    val buffer = ByteArray(64 * 1024)
                    var total = 0L
                    while (true) {
                        val count = input.read(buffer)
                        if (count < 0) break
                        total += count
                        require(total <= MAX_APK && total <= expectedSize) { "APK 超过声明大小" }
                        target.write(buffer, 0, count)
                    }
                    check(total == expectedSize) { "APK 下载不完整" }
                }
            }
        } finally { connection.disconnect() }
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
