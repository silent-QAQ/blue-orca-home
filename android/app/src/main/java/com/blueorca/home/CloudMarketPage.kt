package com.blueorca.home

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import org.json.JSONObject

@Composable
internal fun CloudMarketPage(path: String, open: (AppPage) -> Unit) {
    var tab by rememberSaveable { mutableIntStateOf(1) }
    val tabs = rememberSaveableStateHolder()
    Box(Modifier.fillMaxSize().safeDrawingPadding().imePadding(), contentAlignment = Alignment.TopCenter) {
        Column(Modifier.widthIn(max = 760.dp).fillMaxSize().padding(horizontal = 14.dp)) {
            Row(Modifier.heightIn(min = 56.dp), verticalAlignment = Alignment.CenterVertically) {
                SidebarButton()
                Text("云端市场", Modifier.weight(1f), style = MaterialTheme.typography.titleLarge)
                TextButton(onClick = { open(if (tab == 0) AppPage.Plugins else AppPage.Personas) }) {
                    Text(if (tab == 0) "插件管理" else "我的人格")
                }
            }
            ChatTabs(listOf("插件市场", "人格市场"), tab, true) { tab = it }
            tabs.SaveableStateProvider(tab) {
                if (tab == 0) PluginMarket(path) { open(AppPage.Plugins) }
                else PersonaMarket(path) { open(AppPage.Personas) }
            }
        }
    }
}

@Composable
internal fun MarketError(message: String, retry: () -> Unit) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text(message, Modifier.weight(1f), color = MaterialTheme.colorScheme.error)
        TextButton(onClick = retry) { Text("重试") }
    }
}

private data class PluginPreview(val request: JSONObject, val detail: String)

@Composable
private fun PluginMarket(path: String, manage: () -> Unit) {
    val scope = rememberCoroutineScope()
    var installed by remember { mutableStateOf<Boolean?>(null) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf("") }
    var preview by remember { mutableStateOf<PluginPreview?>(null) }

    fun perform(block: suspend () -> Unit) {
        if (busy) return
        busy = true
        error = ""
        scope.launch {
            try { block() }
            catch (e: Exception) { error = chatError(e) }
            finally { busy = false }
        }
    }
    fun refresh() = perform {
        val plugins = JSONObject(orcaCall(path, chatRequest("plugin_list"))).getJSONArray("plugins")
        installed = plugins.rows { it.getString("id") }.contains("demo.echo")
    }
    fun download() = perform {
        val request = MarketApi.echoPackage()
        val info = JSONObject(orcaCall(path, request))
        check(info.getString("id") == "demo.echo") { "下载的插件与所选插件不符" }
        val permissions = info.getJSONArray("permissions")
        val detail = buildString {
            appendLine("项目仓库 · ${info.getString("version")}")
            appendLine("请求的权限（安装后需单独授权）：")
            for (i in 0 until permissions.length()) {
                appendLine(when (val permission = permissions.getString(i)) {
                    "kv" -> "• 读写插件自己的本机存储"
                    "config" -> "• 读取插件设置"
                    else -> "• $permission"
                })
            }
            append("\n已核对 SHA-256\n${info.getString("sha256")}")
        }
        preview = PluginPreview(request, detail)
    }
    LaunchedEffect(path) { refresh() }
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp)) {
        ChatCard {
            Text("回声便签", style = MaterialTheme.typography.titleMedium)
            Text("大肥鱼之家 · Wasm", color = MaterialTheme.colorScheme.primary)
            Text("给文字加上自定义前缀，或读回上一次保存的原文。内容保存在本机。")
            if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
            if (error.isNotEmpty()) MarketError(error) {
                if (installed == null) refresh() else download()
            }
            if (installed == true) {
                Text("已安装，可在插件管理中查看权限和设置。", color = chatMuted)
                FilledTonalButton(onClick = manage) { Text("管理插件") }
            } else if (installed == false && error.isEmpty()) {
                Button(onClick = ::download, enabled = !busy) { Text("下载并查看权限") }
            }
        }
        Text("已有插件包？可在「插件管理」中导入或更新本地插件。", color = chatMuted,
            style = MaterialTheme.typography.bodySmall)
    }
    preview?.let { item ->
        ChatConfirm("安装回声便签？", item.detail, "安装", { preview = null }) {
            preview = null
            perform {
                orcaCall(path, item.request.put("op", "plugin_install"))
                installed = true
            }
        }
    }
}
