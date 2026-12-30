package com.blueorca.home

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import org.json.JSONObject

private const val TERMUX = "com.termux"
private const val RELEASES = "https://github.com/termux/termux-app/releases"

private object TermuxDownload {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    val state = MutableStateFlow(UpdateState(busy = false))
    private var job: Job? = null

    fun cancel() { job?.cancel() }

    fun start(app: Context) {
        if (state.value.busy) return
        state.value = UpdateState("正在查询 Termux 官方发布…")
        job = scope.launch {
            try {
                val file = withContext(Dispatchers.IO) {
                    val release = JSONObject(GithubUpdate.readText(
                        "https://api.github.com/repos/termux/termux-app/releases/latest", 1_000_000))
                    val tag = release.getString("tag_name")
                    require(tag.matches(Regex("v[0-9][0-9A-Za-z._+-]{0,79}"))) { "Termux 发布标签无效" }
                    val assets = release.getJSONArray("assets")
                    val files = List(assets.length()) { i -> assets.getJSONObject(i).let {
                        it.getString("name") to it.getLong("size")
                    } }
                    val checksum = "termux-app_${tag}%2Bgithub-debug_sha256sums"
                    val sums = GithubUpdate.readText("$RELEASES/download/$tag/$checksum", 16_384)
                    val apk = GithubUpdate.latestTermuxAsset(tag, files, sums, Build.SUPPORTED_ABIS.toList())
                    val accelerate = app.getSharedPreferences("github_updates", Context.MODE_PRIVATE)
                        .getBoolean("accelerate", true)
                    GithubUpdate.downloadApk(app, apk.downloadUrl, apk.size, apk.sha256, apk.tag,
                        "termux-app.apk", accelerate, { state.value = it }) { archive ->
                        check(app.packageManager.getPackageArchiveInfo(archive.absolutePath, 0)?.packageName == TERMUX) {
                            "安装包不是 Termux"
                        }
                    }
                }
                state.value = UpdateState("下载并校验完成", busy = false, apk = file)
            } catch (e: CancellationException) {
                state.value = UpdateState("已取消下载", busy = false)
                throw e
            } catch (e: Exception) {
                state.value = UpdateState(e.message ?: "下载失败", busy = false)
            }
        }
    }
}

@Composable
internal fun TermuxPane() {
    val context = LocalContext.current
    val state by TermuxDownload.state.collectAsState()
    var notice by remember { mutableStateOf("") }
    fun open(intent: Intent?) {
        notice = if (intent == null) "尚未安装 Termux" else runCatching {
            context.startActivity(intent)
        }.exceptionOrNull()?.message.orEmpty()
    }
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState())) {
        ChatCard {
            Text("Termux", style = MaterialTheme.typography.titleLarge)
            Text("从 Termux 官方 GitHub Release 选择适合本机的 APK。下载沿用设置中的 GitHub 加速选项。")
            if (state.message.isNotBlank()) Text(state.message)
            if (state.total > 0) LinearProgressIndicator(progress = {
                (state.bytes.toFloat() / state.total).coerceIn(0f, 1f)
            }, modifier = Modifier.fillMaxWidth())
            if (state.busy) OutlinedButton(onClick = TermuxDownload::cancel) { Text("取消下载") }
            else Button(onClick = { notice = ""; TermuxDownload.start(context.applicationContext) }) { Text("下载官方 APK") }
            state.apk?.let { apk ->
                OutlinedButton(onClick = {
                    notice = try {
                        val needsAccess = !context.packageManager.canRequestPackageInstalls()
                        GithubUpdate.launchInstaller(context, apk)
                        if (needsAccess) "允许安装后，请返回再次点击安装。" else ""
                    } catch (e: Exception) { e.message ?: "无法打开安装器" }
                }) { Text("安装已下载的 APK") }
            }
            OutlinedButton(onClick = { open(context.packageManager.getLaunchIntentForPackage(TERMUX)) }) { Text("打开 Termux") }
            TextButton(onClick = { open(Intent(Intent.ACTION_VIEW, Uri.parse(RELEASES))) }) { Text("查看官方发布") }
            if (notice.isNotBlank()) Text(notice, color = MaterialTheme.colorScheme.error)
        }
    }
}
