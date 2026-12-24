package com.blueorca.home

import android.content.Context
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.*

private val suggestedLines = mapOf(
    "wink" to listOf("嘘，这是我们的小秘密。","看到我眨眼了吗？"),
    "stars" to listOf("哇，好厉害！","再讲一点嘛！"),
    "hearts" to listOf("最喜欢你啦！","给你一颗小心心。"),
    "smile" to listOf("见到你真开心。","今天也一起加油吧！"),
    "nod" to listOf("嗯嗯，我在听。","好呀，就这么办！"),
    "sway" to listOf("陪我摇一摇吧！","游一圈再回来。"),
    "tilt" to listOf("怎么啦？","让我想一想。")
)

@Composable
internal fun ClipEditor(id: String, action: FishAction, busy: Boolean, loading: (Boolean)->Unit, update: (List<String>)->Unit) {
    val clips = action.voices
    val examples = suggestedLines[action.face] ?: suggestedLines[action.gesture]
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var line by remember { mutableStateOf("") }
    var error by remember { mutableStateOf("") }
    var playback by remember { mutableStateOf<Job?>(null) }
    val added = remember { mutableSetOf<String>() }
    DisposableEffect(id) {
        onDispose {
            val kept = decodeActions(context.livePrefs().getString(id.slot("actions"),"[]")).flatMap { it.voices }
            added.filterNot { it in kept }.forEach { context.voiceFile(it).delete() }
        }
    }
    fun add(count: Int = 1, create: suspend (Int)->String) {
        scope.launch {
            loading(true); error=""
            try {
                val next = clips.toMutableList()
                repeat(count) {
                    val clip = create(it)
                    added += clip
                    next += clip
                    update(next.toList())
                }
                line=""
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) { error = chatError(e) }
            finally { loading(false) }
        }
    }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null && uri.scheme == "content") add {
            context.createClip { requireNotNull(context.contentResolver.openInputStream(uri)) }
        }
    }
    HorizontalDivider()
    Text("动作配音 · ${clips.size}/8",fontWeight=FontWeight.Bold)
    Text("每次随机播放一条。选择 30 秒内、8 MiB 以内的音频，或用已绑定的语音模型合成。",color=chatMuted,style=MaterialTheme.typography.bodySmall)
    clips.forEachIndexed { i,clip ->
        Row(verticalAlignment=Alignment.CenterVertically) {
            Text("配音 ${i+1}",Modifier.weight(1f))
            TextButton(onClick={
                playback?.cancel()
                playback = scope.launch {
                    try {
                        check(context.livePrefs().voiceLevel()==VoiceLevel.All) { "请先把壁纸声音切到全部打开。" }
                        AvatarSound.talk(context) { playSpeechFile(context.voiceFile(clip)) }
                    } catch (e: Exception) { error=chatError(e) }
                }
            }) { Text("试听") }
            TextButton(enabled=!busy,onClick={ playback?.cancel();update(clips-clip) }) { Text("移除") }
        }
    }
    if (clips.size < 8) {
        if (examples != null && clips.isEmpty()) {
            Text(examples.joinToString("  ") { "「$it」" },color=chatMuted)
            OutlinedButton(enabled=!busy,onClick={add(examples.size) { context.synthesizeClip(examples[it]) }}) {
                Text("用绑定模型合成这 ${examples.size} 条配音")
            }
        }
        OutlinedTextField(line,{line=it.take(60)},label={Text("配音台词")},enabled=!busy)
        Row {
            TextButton(enabled=!busy,onClick={picker.launch(arrayOf("audio/*"))}) { Text("选音频") }
            TextButton(enabled=!busy && line.isNotBlank(),onClick={add { context.synthesizeClip(line.trim()) }}) { Text("合成并添加") }
        }
    }
    if (busy) LinearProgressIndicator()
    if (error.isNotBlank()) Text(error,color=MaterialTheme.colorScheme.error)
}

@Composable
internal fun DesignStudio(home: HomeRuntime,id: String,catalog: AvatarCatalog) {
    val context = LocalContext.current
    val prefs = context.livePrefs()
    val scope = rememberCoroutineScope()
    var goal by remember { mutableStateOf("") }
    var raw by remember { mutableStateOf("") }
    var design by remember { mutableStateOf<AvatarDesign?>(null) }
    var busy by remember { mutableStateOf(false) }
    var message by remember { mutableStateOf("") }
    var synthesis by remember { mutableStateOf(false) }
    var showJson by remember { mutableStateOf(false) }
    fun task(block: suspend ()->Unit) {
        scope.launch {
            busy=true; message=""
            try { block() }
            catch (e: Exception) { message=chatError(e) }
            finally { busy=false }
        }
    }
    fun parse(text: String) {
        design=null
        val draft = AvatarDesignApi.parse(text,catalog,prefs.outfit())
        val current = prefs.actions()
        draft.action?.let { a ->
            check(current.none { it.id == a.id }) { "动作名已存在，请修改设计稿里的 id 后再预览。" }
            check(current.size < MAX_ACTIONS) { "请先删除一个动作。" }
        }
        design=draft
        synthesis=false
    }
    ChatCard {
        Text("为${prefs.avatarName(id)}设计",fontWeight=FontWeight.Bold)
        Text("用当前会话生成时装、动作和配音台词。要求和设计稿会保留在对话中，确认应用后才修改角色。",color=chatMuted)
        OutlinedTextField(goal,{goal=it.take(600)},label={Text("设计要求")},placeholder={Text("薄荷色裙摆，歪头微笑，随机说两句欢迎词")},modifier=Modifier.fillMaxWidth(),enabled=!busy)
        Button(enabled=!busy && goal.isNotBlank(),onClick={task {
            val thread = checkNotNull(home.thread) { "请先在聊天页选择会话。" }
            check(thread.ready && !thread.loading && thread.turn==null && thread.draft.isBlank() && thread.images.isEmpty()) { "请先处理会话草稿或等待本轮回复。" }
            design=null
            thread.draft = AvatarDesignApi.prompt(catalog,goal.trim())
            thread.submit(designRequest=true)
            val turn = checkNotNull(thread.turn) { "设计要求已放入聊天输入框。" }
            while (thread.turn==turn) delay(150)
            thread.error?.let { error(it) }
            check(home.thread === thread && prefs.avatarId()==id) { "会话或角色已切换。" }
            raw = thread.history.lastOrNull { it.role=="assistant" && it.turnId==turn }?.text.orEmpty().take(12001)
            showJson=true
            parse(raw)
            showJson=false
        }}) { Text("交给 Agent 设计") }
        TextButton(onClick={showJson=!showJson}) { Text(if (showJson) "收起设计稿" else "导入或编辑 JSON 设计稿") }
        if (showJson) {
            OutlinedTextField(raw,{raw=it.take(12000);design=null},label={Text("设计稿 · API 1")},enabled=!busy,maxLines=8,modifier=Modifier.fillMaxWidth())
            Row {
                TextButton(enabled=!busy,onClick={ raw=home.thread?.history?.lastOrNull { it.role=="assistant" }?.text.orEmpty().take(12000);design=null }) { Text("读取最近回复") }
                TextButton(enabled=!busy && raw.isNotBlank(),onClick={task { parse(raw) }}) { Text("查看方案") }
            }
        }
        if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        if (message.isNotEmpty()) Text(message,color=chatMuted)
    }
    design?.let { draft -> ChatCard {
        Text("待应用方案",fontWeight=FontWeight.Bold)
        draft.outfit?.let { style ->
            val base = prefs.outfit()
            (style.pieces.keys + base.pieces.keys).filter { style.pieces[it]!=base.pieces[it] }.forEach { k ->
                val value = style.pieces[k] ?: "original"
                Text("${catalog.parts[k]} · ${fabrics[value] ?: value}")
            }
        }
        draft.action?.let { a -> Text("${a.id} · ${gestures[a.gesture]} / ${faces[a.face]} · ${a.duration} ms · ${a.strength}%") }
        draft.action?.tracks?.takeIf { it.isNotEmpty() }?.let { Text("自编动作 · ${it.size} 条曲线",color=chatMuted) }
        if (draft.lines.isNotEmpty()) {
            draft.lines.forEach { Text("「$it」",color=chatMuted) }
            Row(verticalAlignment=Alignment.CenterVertically) {
                Checkbox(synthesis,{synthesis=it},enabled=!busy)
                Text("用绑定的文字转语音模型合成并绑定 ${draft.lines.size} 条随机配音")
            }
        }
        Row {
            TextButton(enabled=!busy,onClick={design=null}) { Text("放弃") }
            Button(enabled=!busy,onClick={task {
                context.applyDesign(id,draft,synthesis)
                message="方案已应用，可在衣橱和动作配音中调整。"
                design=null
            }}) { Text(if (synthesis) "合成并应用" else "应用方案") }
        }
    } }
}

private suspend fun Context.applyDesign(id: String, draft: AvatarDesign, synthesis: Boolean) {
    val prefs = livePrefs()
    val voices = mutableListOf<String>()
    var saved = false
    try {
        if (synthesis) for (line in draft.lines) voices += synthesizeClip(line)
        check(prefs.avatarId()==id) { "角色已切换，请重新生成。" }
        val edit = prefs.edit()
        val unused = draft.outfit?.let {
            edit.putString(id.slot("outfit"),it.encode())
            prefs.outfit().patches() - it.patches().toSet()
        }.orEmpty()
        draft.action?.let { edit.putString(id.slot("actions"),encodeActions(prefs.actions()+it.copy(voices=voices))) }
        edit.apply()
        saved = true
        unused.forEach { patchFile(it).delete() }
        draft.action?.let { prefs.trigger(it.id) }
    } finally { if (!saved) voices.forEach { voiceFile(it).delete() } }
}
