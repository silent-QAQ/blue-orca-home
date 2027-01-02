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
import kotlinx.coroutines.flow.update
import org.json.JSONObject

private const val TERMUX = "com.termux"
private const val RELEASES = "https://github.com/termux/termux-app/releases"
private object TermuxDownload {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    val state = MutableStateFlow(UpdateState(busy = false))
    private var job: Job? = null

    fun cancel() {
        state.update { it.copy(cancelling = true, message = "正在取消…", rate = 0) }
        job?.cancel()
    }

    private suspend fun resolve(abis: List<String>): GithubApkArtifact {
        val deadline = android.os.SystemClock.elapsedRealtime() + 5000L
        val release = JSONObject(GithubUpdate.readText(
            "https://api.github.com/repos/termux/termux-app/releases/latest", 1_000_000, deadline))
        currentCoroutineContext().ensureActive()
        val tag = release.getString("tag_name")
        require(tag.matches(Regex("v[0-9][0-9A-Za-z._+-]{0,79}")))
        val pinned = GithubUpdate.latestTermuxFallback(abis)
        if (tag == pinned.tag) return pinned
        val assets = release.getJSONArray("assets")
        val files = List(assets.length()) { i -> assets.getJSONObject(i).let {
            it.getString("name") to it.getLong("size")
        } }
        val checksum = "termux-app_${tag}%2Bgithub-debug_sha256sums"
        val sums = GithubUpdate.readText("$RELEASES/download/$tag/$checksum", 16_384, deadline)
        return GithubUpdate.latestTermuxAsset(tag, files, sums, abis)
    }

    fun start(app: Context, accelerate: Boolean, preferred: String?) {
        if (state.value.busy) return
        state.value = UpdateState("正在查询 Termux 官方发布…")
        job = scope.launch {
            try {
                val abis = Build.SUPPORTED_ABIS.toList()
                val latest = try { withContext(Dispatchers.IO) { resolve(abis) } }
                    catch (e: CancellationException) { throw e }
                    catch (_: Exception) { null }
                val apk = latest ?: GithubUpdate.latestTermuxFallback(abis)
                val version = "${apk.tag} · ${apk.fileName.substringAfterLast("debug_").removeSuffix(".apk")}" +
                    if (latest == null) " · 官方查询失败，使用内置清单" else ""
                val file = withContext(Dispatchers.IO) {
                    GithubUpdate.downloadApk(app, apk.downloadUrl, apk.size, apk.sha256, version,
                        "termux-app.apk", accelerate, { next -> state.update { if (it.cancelling) it else next } }, preferred) { archive ->
                        check(app.packageManager.getPackageArchiveInfo(archive.absolutePath, 0)?.packageName == TERMUX) {
                            "安装包不是 Termux"
                        }
                    }
                }
                state.value = state.value.copy(message = "下载并校验完成", busy = false, apk = file, rate = 0)
            } catch (e: CancellationException) {
                state.value = UpdateState("已取消下载", busy = false)
                throw e
            } catch (e: Exception) {
                state.value = state.value.copy(message = "下载失败：${e.message?.take(120) ?: "请检查网络和存储空间"}", rate = 0, busy = false, probing = false, cancelling = false)
            }
        }
    }
}

@Composable
internal fun TermuxPane() {
    val context = LocalContext.current
    val state by TermuxDownload.state.collectAsState()
    val prefs = remember(context) { context.getSharedPreferences("github_updates", Context.MODE_PRIVATE) }
    var accelerate by remember { mutableStateOf(prefs.getBoolean("termux_accelerate", prefs.getBoolean("accelerate", true))) }
    var preferred by remember { mutableStateOf<String?>(null) }
    var expanded by remember { mutableStateOf(false) }
    var notice by remember { mutableStateOf("") }
    fun open(intent: Intent?) {
        notice = if (intent == null) "尚未安装 Termux" else runCatching {
            context.startActivity(intent)
        }.exceptionOrNull()?.message.orEmpty()
    }
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState())) {
        ChatCard {
            Text("外部 Termux · 可选兼容模式", style = MaterialTheme.typography.titleLarge)
            Text("仅完整软件包管理和外部插件需要单独安装。内置环境请在命令行页初始化。")
            Row(verticalAlignment = androidx.compose.ui.Alignment.CenterVertically) {
                Text("自动测速选源", Modifier.weight(1f))
                Switch(accelerate, { accelerate = it; prefs.edit().putBoolean("termux_accelerate", it).apply() }, enabled = !state.busy)
            }
            if (accelerate) {
                Text("并行比较官方和 ${GithubUpdate.mirrorCount} 条加速线路，最多取样 ${updateSize(GithubUpdate.sampleBudgetBytes)}。失败时自动换线重下。", style = MaterialTheme.typography.bodySmall)
                Box {
                    OutlinedButton(onClick = { expanded = true }, enabled = !state.busy) { Text("优先线路：${preferred ?: "自动选最快"} ▾") }
                    DropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }) {
                        (listOf<String?>(null) + GithubUpdate.routeNames).forEach { name ->
                            DropdownMenuItem(text = { Text(name ?: "自动选最快") }, onClick = { preferred = name; expanded = false })
                        }
                    }
                }
            } else Text("仅使用 GitHub 官方线路")
            if (state.version.isNotBlank()) Text(state.version, color = chatMuted)
            if (state.message.isNotBlank()) Text(state.message, fontWeight = androidx.compose.ui.text.font.FontWeight.Medium)
            if (state.probing) {
                LinearProgressIndicator(progress = { state.rates.size.toFloat() / GithubUpdate.routeNames.size }, modifier = Modifier.fillMaxWidth())
            } else if (state.total > 0) {
                val fraction = (state.bytes.toDouble() / state.total).coerceIn(0.0, 1.0)
                LinearProgressIndicator(progress = { fraction.toFloat() }, modifier = Modifier.fillMaxWidth())
                Text("${(fraction * 100).toInt()}% · ${updateSize(state.bytes)} / ${updateSize(state.total)}")
                if (state.rate > 0) {
                    val seconds = (state.total - state.bytes + state.rate - 1) / state.rate
                    Text("${updateSize(state.rate)}/s · 预计还需 ${seconds / 60} 分 ${seconds % 60} 秒", color = chatMuted)
                }
            } else if (state.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
            if (state.busy) {
                OutlinedButton(onClick = TermuxDownload::cancel, enabled = !state.cancelling) {
                    Text(if (state.cancelling) "正在取消…" else "取消下载")
                }
            } else Button(onClick = { notice = ""; TermuxDownload.start(context.applicationContext, accelerate, preferred) }) {
                Text(if (accelerate) "测速并下载 Termux" else "从官方直接下载")
            }
            if (state.probing || state.rates.isNotEmpty()) {
                GithubUpdate.routeNames.forEach { name ->
                    val rate = state.rates[name]
                    val label = when {
                        name in state.failed -> "下载失败"
                        rate == null -> "测速中…"
                        rate == 0L -> "未测出速度"
                        else -> "${updateSize(rate)}/s"
                    }
                    Row(Modifier.fillMaxWidth()) {
                        Text(name, Modifier.weight(1f), color = if (state.selected == name) MaterialTheme.colorScheme.primary else chatMuted)
                        Text(if (state.selected == name && name !in state.failed) "已选 · $label" else label)
                    }
                }
            }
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
