package com.blueorca.home

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.provider.Settings
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

private val command = Regex("""(?:请)?(?:帮我|给我)?(?:打开|启动|切换到)\s*([\p{L}\p{N} ._+·-]{1,48})[。！!]?""")
internal fun openName(text: String): String? = command.matchEntire(text.trim())?.groupValues?.get(1)?.trim()
    ?.takeIf { it.isNotEmpty() && !it.contains(Regex("然后|并且|之后|发送给|怎么|如何")) }
internal fun Context.launchQuery(text: String) = if (livePrefs().getBoolean("open_commands",false)) openName(text) else null
internal fun Context.showAppPicker(name: String = "") {
    runCatching {
        startActivity(Intent(this,AppPickerActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK).putExtra("name",name))
    }.onFailure { Toast.makeText(this,"请允许后台弹出界面，或在手机助手中打开应用。",Toast.LENGTH_SHORT).show() }
}

internal data class LauncherItem(val label: String, val pkg: String, val activity: String)
private fun String.searchKey() = lowercase().filterNot(Char::isWhitespace)
private val aliases=mapOf("微信" to "com.tencent.mm","wechat" to "com.tencent.mm","qq" to "com.tencent.mobileqq",
    "支付宝" to "com.eg.android.AlipayGphone","b站" to "tv.danmaku.bili","哔哩哔哩" to "tv.danmaku.bili",
    "抖音" to "com.ss.android.ugc.aweme","淘宝" to "com.taobao.taobao","高德地图" to "com.autonavi.minimap")
internal fun launcherMatches(all: List<LauncherItem>, query: String, exact: Boolean): List<LauncherItem> {
    val key=query.searchKey()
    if (key.isBlank()) return if (exact) emptyList() else all
    val known=aliases[key]
    return all.filter {
        val label=it.label.searchKey(); val pkg=it.pkg.lowercase()
        if (exact) (if (known!=null) it.pkg==known else label==key || pkg==key)
        else label.contains(key) || pkg.contains(key) || it.pkg==known
    }.sortedBy { if (it.pkg==known || it.label.searchKey()==key) 0 else 1 }
}

@Suppress("DEPRECATION")
internal fun Context.launchers(): List<LauncherItem> = packageManager.queryIntentActivities(
    Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER),0).mapNotNull { result ->
    val info=result.activityInfo ?: return@mapNotNull null
    if (info.packageName==packageName || !info.enabled || !info.exported || !info.applicationInfo.enabled) return@mapNotNull null
    val label=runCatching { result.loadLabel(packageManager).toString().lineSequence().first().take(80) }.getOrDefault(info.packageName)
    LauncherItem(label,info.packageName,info.name)
}.distinctBy { it.pkg to it.activity }.sortedBy { it.label.searchKey() }

internal fun taskLaunchers(apps: List<LauncherItem>, task: String): List<LauncherItem> {
    val text = task.searchKey()
    val names = apps.flatMap { listOf(it.label.searchKey(), it.pkg.lowercase()) } + aliases.keys
    val matches = names.distinct().filter { name ->
        name.isNotBlank() && (name in text) &&
            (name.any { it.code > 127 } || Regex("(?<![a-z0-9._])${Regex.escape(name)}(?![a-z0-9._])").containsMatchIn(task.lowercase()))
    }
        .sortedWith(compareBy<String> { text.indexOf(it) }.thenByDescending { it.length })
    val chosen = mutableListOf<LauncherItem>()
    var end = 0
    for (name in matches) {
        val start = text.indexOf(name)
        if (start < end) continue
        val candidates = launcherMatches(apps, name, true)
        if (candidates.isEmpty()) continue
        val item = candidates.singleOrNull() ?: return emptyList()
        if (item.pkg !in setOf("android", "com.android.settings", "com.android.systemui", "com.android.packageinstaller") &&
            !item.pkg.endsWith(".permissioncontroller") && chosen.none { it.pkg == item.pkg }) chosen.add(item)
        end = start + name.length
    }
    return chosen.take(6)
}

class AppPickerActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val original=intent.getStringExtra("name").orEmpty()
        // The dialog can be dismissed during package enumeration. Never launch after onPause.
        setContent {
            MaterialTheme(colorScheme=palette) {
                val service=PhoneAssistantService.connected
                var query by remember { mutableStateOf(original) }
                var all by remember { mutableStateOf<List<LauncherItem>?>(null) }
                var issue by remember { mutableStateOf("") }
                var loading by remember { mutableStateOf(false) }
                fun open(item: LauncherItem) {
                    if (service==null || isFinishing || !lifecycle.currentState.isAtLeast(androidx.lifecycle.Lifecycle.State.RESUMED)) return
                    if (service.launchApp(ComponentName(item.pkg,item.activity))) finish()
                    else issue="启动失败。请确认已解锁、已结束接管，且应用仍可用。"
                }
                var auto by remember { mutableStateOf(savedInstanceState==null && original.isNotEmpty() && service!=null) }
                LaunchedEffect(service) {
                    if (service==null) return@LaunchedEffect
                    loading=true
                    try {
                        val apps=withContext(Dispatchers.IO) { launchers() }
                        all=apps
                        if (auto && query==original) {
                            auto=false
                            val unique=launcherMatches(apps,original,true).singleOrNull()
                            if (unique!=null && !isFinishing && awake() && lifecycle.currentState.isAtLeast(androidx.lifecycle.Lifecycle.State.RESUMED)) {
                                if (service.launchApp(ComponentName(unique.pkg,unique.activity))) finish()
                                else issue="未能启动，请解锁并结束接管后重试。"
                            }
                        }
                    } catch (_: RuntimeException) { issue="无法读取桌面应用，请稍后重试。" }
                    finally { loading=false }
                }
                val results=remember(all,query) { launcherMatches(all.orEmpty(),query,false) }
                AlertDialog(onDismissRequest={finish()},title={ Text("打开应用") },text={
                    Column(verticalArrangement=Arrangement.spacedBy(10.dp)) {
                        if (service==null) {
                            Text("请在无障碍设置中启用「大肥鱼之家 · 手机助手」，返回后选择应用。")
                            Button(onClick={ runCatching { startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)) }
                                .onFailure { issue="请在系统设置中搜索无障碍。" } }) { Text("打开无障碍设置") }
                        } else {
                            OutlinedTextField(query,{auto=false; query=it.take(80)},singleLine=true,label={Text("应用名称或包名")})
                            if (loading) LinearProgressIndicator(Modifier.fillMaxWidth())
                            else if (results.isEmpty()) Text("没有匹配的桌面应用，请换个名称。")
                            else LazyColumn(Modifier.heightIn(max=360.dp)) {
                                items(results) { item ->
                                    Column(Modifier.fillMaxWidth().clickable { open(item) }.padding(vertical=10.dp)) {
                                        Text(item.label,style=MaterialTheme.typography.titleMedium)
                                        Text(item.pkg,color=chatMuted,style=MaterialTheme.typography.bodySmall)
                                    }
                                    HorizontalDivider()
                                }
                            }
                        }
                        if (issue.isNotEmpty()) Text(issue,color=MaterialTheme.colorScheme.error)
                    }
                },confirmButton={ TextButton(onClick={finish()}) {Text("关闭")} })
            }
        }
    }
}
