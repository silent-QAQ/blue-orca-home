package com.blueorca.home

import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import org.json.JSONArray
import org.json.JSONObject

private data class MediaSite(val name: String, val url: String)
private val defaultMediaSites = listOf(
    MediaSite("QQ 空间", "https://i.qq.com/"),
    MediaSite("B 站", "https://www.bilibili.com/"),
    MediaSite("小黑盒", "https://www.xiaoheihe.cn/app/bbs/"),
)

@Composable
internal fun CommunityPage(open: (AppPage) -> Unit) {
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
        Text("点开网站后，在页面内完成登录。登录会话由 WebView 保存；此处只保存网站名称和地址。")
        sites.forEach { site ->
            ChatCard {
                Text(site.name, style = MaterialTheme.typography.titleMedium)
                Text(site.url)
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Button(onClick = { context.startActivity(Intent(context, MediaLoginActivity::class.java).putExtra("url", site.url).putExtra("title", site.name)) }) { Text("登录 / 打开") }
                    if (site !in defaultMediaSites) OutlinedButton(onClick = {
                        sites = sites - site
                        prefs.edit().putString("sites", writeSites(sites)).apply()
                    }) { Text("移除") }
                }
            }
        }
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
        confirmButton = { TextButton(onClick = {
            val uri = runCatching { Uri.parse(address.trim()) }.getOrNull()
            if (name.isNotBlank() && uri?.scheme == "https" && !uri.host.isNullOrBlank()) {
                val site = MediaSite(name.trim(), uri.toString())
                sites = sites.filterNot { it.name == site.name } + site
                prefs.edit().putString("sites", writeSites(sites)).apply()
                showAdd = false; name = ""; address = ""
            }
        }) { Text("保存") } }, dismissButton = { TextButton(onClick = { showAdd = false }) { Text("取消") } }
    )
}

private fun readSites(raw: String?): List<MediaSite> {
    val saved = runCatching { JSONArray(raw ?: "[]").let { a -> (0 until a.length()).map { a.getJSONObject(it).let { o -> MediaSite(o.getString("name"), o.getString("url")) } } } }.getOrDefault(emptyList())
    return defaultMediaSites + saved.filter { it.name.isNotBlank() && Uri.parse(it.url).scheme == "https" && it !in defaultMediaSites }
}
private fun writeSites(sites: List<MediaSite>) = JSONArray().also { a -> sites.filter { it !in defaultMediaSites }.forEach { a.put(JSONObject().put("name", it.name).put("url", it.url)) } }.toString()
