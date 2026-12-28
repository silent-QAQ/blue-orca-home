package com.blueorca.home

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.widget.Toast
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

internal const val QZONE_HOME = "https://i.qq.com/"
internal const val HEYBOX_HOME = "https://www.xiaoheihe.cn/app/bbs/"

private fun validMediaUrl(url: String) = runCatching {
    val uri = java.net.URI(url)
    uri.scheme == "https" && !uri.host.isNullOrBlank() && uri.rawUserInfo == null
}.getOrDefault(false)

internal fun openMediaSite(context: Context, url: String) {
    if (!validMediaUrl(url)) return
    try {
        context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)).addCategory(Intent.CATEGORY_BROWSABLE))
    } catch (_: android.content.ActivityNotFoundException) {
        Toast.makeText(context, "请安装或启用浏览器", Toast.LENGTH_LONG).show()
    } catch (_: SecurityException) {
        Toast.makeText(context, "系统不允许打开该网址", Toast.LENGTH_LONG).show()
    }
}

private data class MediaSite(val name: String, val url: String)
private val defaultMediaSites = listOf(
    MediaSite("QQ 空间", QZONE_HOME),
    MediaSite("B 站", "https://www.bilibili.com/"),
    MediaSite("小黑盒", HEYBOX_HOME),
)

@Composable
internal fun CommunityPage(home: HomeRuntime, open: (AppPage) -> Unit) {
    val context = LocalContext.current
    val prefs = remember(context) { context.getSharedPreferences("media_sites", 0) }
    var sites by remember { mutableStateOf(readSites(prefs.getString("sites", null))) }
    var showAdd by remember { mutableStateOf(false) }
    var name by remember { mutableStateOf("") }
    var address by remember { mutableStateOf("") }
    Column(Modifier.fillMaxSize().safeDrawingPadding().verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            SidebarButton()
            Text("媒体账号", Modifier.weight(1f).padding(top = 12.dp), style = MaterialTheme.typography.titleLarge)
        }
        Text("登录和退出请在浏览器或系统指定的应用中完成。账号备注仅保存在本机，Agent 不会读取浏览器登录信息。")
        sites.forEach { site -> key(site.url) {
            val accountKey = "account:${site.url}"
            var account by remember { mutableStateOf(prefs.getString(accountKey, "").orEmpty()) }
            var editing by remember { mutableStateOf(false) }
            ChatCard {
                Text(site.name, style = MaterialTheme.typography.titleMedium)
                Text(site.url)
                if (account.isNotBlank()) Text("账号备注：$account")
                if (site.url == QZONE_HOME) {
                    QqChannelStatus(home, account, { open(AppPage.Channels) }) {
                        account = it
                        prefs.edit().putString(accountKey, it).apply()
                    }
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Button(onClick = { openMediaSite(context, site.url) }) { Text("登录 / 打开") }
                    OutlinedButton(onClick = { editing = true }) { Text("设置账号") }
                }
                if (site !in defaultMediaSites) TextButton(onClick = {
                    sites = sites - site
                    prefs.edit().remove(accountKey).putString("sites", writeSites(sites)).apply()
                }) { Text("移除网站") }
            }
            if (editing) {
                var value by remember { mutableStateOf(account) }
                val qq = site.url == QZONE_HOME
                AlertDialog(onDismissRequest = { editing = false }, title = { Text(site.name) },
                    text = {
                        OutlinedTextField(value, { value = it.take(64) }, singleLine = true,
                            label = { Text(if (qq) "QQ 号" else "账号备注") },
                            supportingText = { Text("留空可清除备注，不会退出网站。") })
                    },
                    confirmButton = {
                        TextButton(enabled = !qq || value.isBlank() || value.trim().matches(Regex("[1-9][0-9]{4,15}")),
                            onClick = {
                                account = value.trim()
                                prefs.edit().putString(accountKey, account.ifBlank { null }).apply()
                                editing = false
                            }) { Text("保存") }
                    }, dismissButton = { TextButton({ editing = false }) { Text("取消") } })
            }
        } }
        OutlinedButton(onClick = { showAdd = true }) { Text("添加自定义网站") }
        ChatCard {
            Text("Agent 社区草稿", style = MaterialTheme.typography.titleMedium)
            Text("让 Agent 起草 QQ 空间日记、B 站评论或小黑盒帖子，再到 Agent 任务的「社区草稿」中检查内容。")
            Button(onClick = { open(AppPage.Agent) }) { Text("前往 Agent 任务") }
        }
    }
    if (showAdd) AlertDialog(
        onDismissRequest = { showAdd = false }, title = { Text("添加网站账号") },
        text = { Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            OutlinedTextField(name, { name = it }, label = { Text("网站名称") }, singleLine = true)
            OutlinedTextField(address, { address = it }, label = { Text("登录网址（https://）") }, singleLine = true)
        } },
        confirmButton = { TextButton(enabled = name.isNotBlank() && validMediaUrl(address.trim()) &&
            sites.none { it.name == name.trim() || it.url == address.trim() }, onClick = {
                sites = sites + MediaSite(name.trim(), address.trim())
                prefs.edit().putString("sites", writeSites(sites)).apply()
                showAdd = false; name = ""; address = ""
        }) { Text("保存") } }, dismissButton = { TextButton(onClick = { showAdd = false }) { Text("取消") } }
    )
}

@Composable
private fun QqChannelStatus(home: HomeRuntime, account: String, configure: () -> Unit, select: (String) -> Unit) {
    val scope = rememberCoroutineScope()
    var checking by remember { mutableStateOf(false) }
    var failed by remember { mutableStateOf(false) }
    val snapshot = home.channelSnapshot
    val bot = snapshot.optString("botId").takeIf {
        !failed && snapshot.optBoolean("connected") && it.matches(Regex("[1-9][0-9]{4,15}"))
    }
    Text(when {
        checking -> "正在检查 QQ 渠道…"
        failed -> "无法读取 QQ 渠道状态"
        bot == null -> "OneBot 未连接或未返回 QQ 号"
        account.isEmpty() -> "OneBot 已连接：$bot"
        account == bot -> "OneBot 已连接，QQ 号与备注一致"
        else -> "OneBot 当前为 $bot，与备注不一致"
    })
    Text("渠道连接只用于核对机器人账号，空间登录以网页为准。", style = MaterialTheme.typography.bodySmall)
    if (bot != null && account != bot) TextButton({ select(bot) }) { Text("用 $bot 作为备注") }
    Row {
        TextButton(configure) { Text("配置 QQ 渠道") }
        TextButton(enabled = !checking, onClick = {
            checking = true
            scope.launch {
                try {
                    home.channel(chatRequest("channel_status"))
                    failed = false
                } catch (e: CancellationException) { throw e }
                catch (_: Exception) { failed = true }
                finally { checking = false }
            }
        }) { Text("检查连接") }
    }
}

private fun readSites(raw: String?): List<MediaSite> {
    val saved = runCatching { JSONArray(raw ?: "[]").let { a -> (0 until a.length()).map { a.getJSONObject(it).let { o -> MediaSite(o.getString("name"), o.getString("url")) } } } }.getOrDefault(emptyList())
    return (defaultMediaSites + saved.filter { it.name.isNotBlank() && validMediaUrl(it.url) })
        .distinctBy { it.url }.distinctBy { it.name }
}
private fun writeSites(sites: List<MediaSite>) = JSONArray().also { a -> sites.filter { it !in defaultMediaSites }.forEach { a.put(JSONObject().put("name", it.name).put("url", it.url)) } }.toString()
