package com.blueorca.home

import android.content.SharedPreferences
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.*
import android.graphics.BitmapFactory
import java.util.UUID

@Composable
internal fun CharacterPage(home: HomeRuntime) {
    val context = LocalContext.current
    val prefs = context.livePrefs()
    val scope = rememberCoroutineScope()
    var id by remember { mutableStateOf(prefs.avatarId()) }
    var ids by remember { mutableStateOf(prefs.characters()) }
    var mode by remember { mutableStateOf(prefs.voiceLevel()) }
    var bubble by remember { mutableStateOf(prefs.getBoolean("bubble",true)) }
    var busy by remember { mutableStateOf(false) }
    var status by remember { mutableStateOf("") }
    var removing by remember { mutableStateOf(false) }
    var tab by remember { mutableIntStateOf(0) }
    fun select(next: String) {
        prefs.edit().putString("avatar",next).remove("avatar_failed").apply()
        status = ""
        id = next
    }
    DisposableEffect(prefs) {
        val listener = SharedPreferences.OnSharedPreferenceChangeListener { _, key ->
            when (key) {
                "avatar" -> { AvatarSound.characterChanged(); id = prefs.avatarId() }
                "characters" -> ids = prefs.characters()
                "voice_level" -> mode = prefs.voiceLevel()
                "avatar_failed" -> if (prefs.contains(key)) status = "模型加载失败，已恢复内置角色。"
            }
        }
        prefs.registerOnSharedPreferenceChangeListener(listener)
        onDispose { prefs.unregisterOnSharedPreferenceChangeListener(listener) }
    }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) scope.launch {
            busy = true
            try {
                select(withContext(Dispatchers.IO) { context.importAvatar(uri) })
                tab = 0
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) { status = if (e is IllegalArgumentException || e is IllegalStateException) e.message.orEmpty() else "无法导入，请检查模型包是否完整。" }
            catch (_: OutOfMemoryError) { status = "贴图过大，请缩小后再导入。" }
            finally { busy = false }
        }
    }
    Column(Modifier.fillMaxSize().safeDrawingPadding().imePadding().padding(horizontal=14.dp),horizontalAlignment=Alignment.CenterHorizontally) {
        Row(Modifier.widthIn(max=600.dp).fillMaxWidth().heightIn(min=54.dp),verticalAlignment=Alignment.CenterVertically) {
            SidebarButton()
            Text("角色外观",Modifier.weight(1f),fontWeight=FontWeight.Bold,style=MaterialTheme.typography.titleLarge)
            TextButton(enabled=!busy,onClick={ picker.launch(arrayOf("application/zip","application/x-zip-compressed","application/octet-stream")) }) { Text(if (busy) "导入中…" else "导入 ZIP") }
        }
        if (home.visible) FishBackground(Modifier.widthIn(max=600.dp).fillMaxWidth().fillMaxHeight(.28f),false,preview=true)
        if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        if (status.isNotBlank()) Text(status,color=MaterialTheme.colorScheme.error)
        TabRow(selectedTabIndex=tab,modifier=Modifier.widthIn(max=600.dp)) {
            listOf("衣橱","动作配音","Agent 设计").forEachIndexed { i, title -> Tab(selected=tab==i,onClick={tab=i},text={Text(title)}) }
        }
        key(id,tab) {
            val catalog = remember(id) { runCatching { context.catalog(id) }.getOrNull() }
            Column(Modifier.widthIn(max=600.dp).fillMaxWidth().weight(1f).verticalScroll(rememberScrollState()).padding(vertical=12.dp),verticalArrangement=Arrangement.spacedBy(12.dp)) {
                if (tab == 0) {
                    ChatCard {
                        ChatChoice("当前角色",id,(listOf(DEFAULT_AVATAR)+ids).map { it to prefs.avatarName(it) },!busy,::select)
                        Text("聊天与动态壁纸同步切换。导入包需包含一个 model3.json、对应的 moc3 和 PNG 贴图。",color=chatMuted,style=MaterialTheme.typography.bodySmall)
                        if (id != DEFAULT_AVATAR) TextButton(onClick={ removing=true },enabled=!busy) { Text("移除此角色",color=MaterialTheme.colorScheme.error) }
                        if (catalog?.lips == false) Text("此模型没有可识别的口型参数。",color=chatMuted)
                    }
                    if (catalog != null) Wardrobe(id,catalog,prefs)
                }
                if (tab != 2) ChatCard {
                    Row(verticalAlignment=Alignment.CenterVertically) {
                        Text("AI 回复气泡",Modifier.weight(1f),fontWeight=FontWeight.Bold)
                        Switch(bubble,{ bubble=it; prefs.edit().putBoolean("bubble",it).apply(); if (!it) AvatarBubble.clear() })
                    }
                    Text("每页最多四行，5 秒后翻页或收起。锁屏隐藏。",color=chatMuted,style=MaterialTheme.typography.bodySmall)
                    ChatChoice("壁纸声音",mode.name,VoiceLevel.entries.map { it.name to it.title },true) { prefs.setVoiceLevel(VoiceLevel.valueOf(it)) }
                    Text("悬浮球的扬声器可切换档位。全部打开时播放动作配音和对话语音。",color=chatMuted,style=MaterialTheme.typography.bodySmall)
                }
                if (tab == 1) ActionLibrary()
                if (tab == 2 && catalog != null) DesignStudio(home,id,catalog)
            }
        }
    }
    if (removing) ChatConfirm("移除${prefs.avatarName(id)}？","将删除该角色的模型、配音、动作和时装。","移除",{ removing=false }) {
        removing=false
        if (id != DEFAULT_AVATAR) {
            val old = id
            val voices = prefs.actions().flatMap { it.voices }
            val patches = prefs.outfit().patches()
            select(DEFAULT_AVATAR)
            val edit = prefs.edit().putStringSet("characters",ids.toSet()-old)
            prefs.all.keys.filter { it.endsWith(":$old") }.forEach { edit.remove(it) }
            edit.apply()
            scope.launch(Dispatchers.IO) {
                voices.forEach { context.voiceFile(it).delete() }
                patches.forEach { context.patchFile(it).delete() }
                context.avatarDir(old).deleteRecursively()
            }
        }
    }
}

@Composable
private fun Wardrobe(id: String,catalog: AvatarCatalog,prefs: SharedPreferences) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var issue by remember { mutableStateOf("") }
    var loading by remember { mutableStateOf(false) }
    var style by remember(id) { mutableStateOf(prefs.outfit()) }
    var slot by remember(id) { mutableStateOf(catalog.parts.keys.firstOrNull().orEmpty()) }
    fun apply(next: AvatarOutfit) {
        if (prefs.avatarId() != id || next.pieces.size > 64) return
        val old = style.patches() - next.patches().toSet()
        style = next
        prefs.edit().putString(id.slot("outfit"),next.encode()).apply()
        old.forEach { context.patchFile(it).delete() }
    }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri?.scheme == "content") scope.launch {
            loading=true
            issue=""
            val part = slot
            val key = "png:${UUID.randomUUID()}"
            val target = context.patchFile(key)
            try {
                withContext(Dispatchers.IO) {
                    requireNotNull(context.contentResolver.openInputStream(uri)).use { source ->
                        replaceVisual(target,source,8L*1024*1024) { file ->
                            val bounds = BitmapFactory.Options().apply { inJustDecodeBounds=true }
                            BitmapFactory.decodeFile(file.path,bounds)
                            require(bounds.outMimeType=="image/png" && bounds.outWidth in 1..4096 && bounds.outHeight in 1..4096) { "请选择 4096×4096 以内的 PNG。" }
                            requireNotNull(decodeVisual(file.path,1024)).recycle()
                        }
                    }
                }
                val next = style.copy(pieces=style.pieces+(part to key))
                require(next.patches().size<=8) { "每个角色同时最多使用 8 张自定义贴图。" }
                apply(next)
            } catch (e: Exception) { issue = chatError(e) }
            finally {
                if (key !in style.patches()) target.delete()
                loading=false
            }
        }
    }
    ChatCard {
        Row(verticalAlignment=Alignment.CenterVertically) {
            Text("局部换装",Modifier.weight(1f),fontWeight=FontWeight.Bold)
            TextButton(onClick={ apply(AvatarOutfit()) }) { Text("恢复原装") }
        }
        if (id == DEFAULT_AVATAR) {
            LazyRow(horizontalArrangement=Arrangement.spacedBy(6.dp)) {
                outfits.forEach { (name,outfit) -> item { FilterChip(style==outfit,{apply(outfit)},{Text(name)}) } }
            }
            Row(verticalAlignment=Alignment.CenterVertically) {
                Text("头饰 · 钢盆",Modifier.weight(1f)); Switch(style.bowl,{apply(style.copy(bowl=it))})
            }
        }
        if (slot.isNotBlank()) {
            ChatChoice("部位",slot,catalog.parts.toList(),true) { slot=it }
            val selected = style.pieces[slot] ?: "original"
            Text("当前 · ${if (selected.startsWith("png:")) "自定义贴图" else fabrics[selected] ?: selected}",color=chatMuted)
            OutlinedButton(onClick={picker.launch(arrayOf("image/png"))},enabled=!loading) { Text("替换此部位的 PNG 贴图") }
            Text("透明 PNG 会按每个网格的纹理边界铺满。选「原样」可恢复。",color=chatMuted,style=MaterialTheme.typography.bodySmall)
            if (issue.isNotBlank()) Text(issue,color=MaterialTheme.colorScheme.error)
            LazyRow(horizontalArrangement=Arrangement.spacedBy(10.dp)) {
                fabrics.forEach { (code,label) -> item {
                    Column(Modifier.clickable {
                        apply(style.copy(pieces=if (code=="original") style.pieces-slot else style.pieces+(slot to code)))
                    }.padding(4.dp),horizontalAlignment=Alignment.CenterHorizontally) {
                        val color = if ('#' in code) Color(android.graphics.Color.parseColor("#"+code.substringAfter('#'))) else Color(0xFFE9F2F4)
                        Box(Modifier.size(36.dp).border(if (code==selected) 3.dp else 1.dp,if (code==selected) MaterialTheme.colorScheme.primary else Color.LightGray,CircleShape)
                            .padding(4.dp).background(color,CircleShape),contentAlignment=Alignment.Center) {
                            if (code=="hide") Text("×") else if (code.startsWith("stripe")) Text("///",color=Color.White)
                        }
                        Text(label,style=MaterialTheme.typography.labelSmall)
                    }
                } }
            }
        }
    }
}
