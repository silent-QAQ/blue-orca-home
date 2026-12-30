package com.blueorca.home

import android.content.Intent
import android.Manifest
import android.content.pm.PackageManager
import android.graphics.BitmapFactory
import android.media.projection.MediaProjectionManager
import android.os.Bundle
import android.util.Base64
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.*
import java.util.UUID

class QuickChatActivity : ComponentActivity() {
    private val home get() = (application as OrcaApplication).home
    private var mode by mutableStateOf("")
    private var issue by mutableStateOf("")
    private var press by mutableStateOf<VoicePress?>(null)
    private var voiceJob by mutableStateOf<Job?>(null)
    private var voiceMode by mutableStateOf("")
    private var speechMode by mutableStateOf(SpeechMode.Local)
    private var permission by mutableStateOf(false)
    private val microphone = registerForActivityResult(ActivityResultContracts.RequestPermission()) {
        permission = it
        if (!it) { voiceMode = ""; issue = "需要麦克风权限才能录音。" }
    }
    private var ticket = ""
    private val capture = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        if (result.resultCode != RESULT_OK || result.data == null) { finish(); return@registerForActivityResult }
        try {
            startForegroundService(Intent(this, ScreenFrameService::class.java).putExtra("consent", result.data).putExtra("ticket", ticket))
        } catch (_: RuntimeException) { ScreenFrame.issue = "系统未允许截图，请重新尝试。" }
    }
    private fun listen(free: Boolean) {
        mode = "chat"
        issue = ""
        speechMode = livePrefs().captureMode(free)
        permission = checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED
        voiceMode = if (free) "free" else "voice"
    }
    override fun onCreate(savedInstanceState: Bundle?) {
        val state = savedInstanceState
        super.onCreate(state)
        home.start()
        home.service?.suspendBall(true)
        ticket = state?.getString("ticket") ?: UUID.randomUUID().toString()
        mode = state?.getString("mode") ?: intent.getStringExtra("mode").orEmpty()
        if (mode == "capture" && state != null && ticket != ScreenFrame.owner) { finish(); return }
        if (state == null) when (mode) {
            "voice", "free" -> listen(mode == "free")
            "capture" -> {
                ScreenFrame.clear(); ScreenFrame.owner = ticket
                try { capture.launch(requireNotNull(getSystemService(MediaProjectionManager::class.java)).createScreenCaptureIntent()) }
                catch (_: RuntimeException) { ScreenFrame.issue = "此设备不支持系统截图授权。" }
            }
        }
        setContent {
            MaterialTheme(colorScheme = palette) {
                LaunchedEffect(home.status) {
                    if (home.status is CoreStatus.Ready && home.thread == null && home.lastSession.isNotBlank()) {
                        try {
                            val snapshot = org.json.JSONObject(orcaCall(home.path, chatRequest("snapshot")))
                            val session = snapshot.getJSONArray("sessions").rows {
                                ChatSession(it.getString("id"), it.string("title"), it.string("persona_id"), it.flag("isolated"))
                            }.find { it.id == home.lastSession }
                            if (home.thread == null && session != null) home.select(session, false)
                        } catch (e: Exception) { issue = chatError(e) }
                    }
                }
                if (mode == "chat" || ScreenFrame.bytes != null || ScreenFrame.issue.isNotEmpty()) {
                    Panel(home.thread)
                    if (!home.visible) ApprovalDialog(home.path, false)
                }
            }
        }
    }
    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        if (intent.getStringExtra("mode") == "free" && mode == "chat" && ScreenFrame.bytes == null) {
            if (voiceMode.isEmpty()) listen(true) else endVoice()
        }
    }
    override fun onSaveInstanceState(outState: Bundle) {
        outState.putString("ticket", ticket); outState.putString("mode", mode)
        super.onSaveInstanceState(outState)
    }
    override fun onStop() {
        endVoice()
        super.onStop()
        if (!isChangingConfigurations && (mode == "chat" || ScreenFrame.bytes != null || ScreenFrame.issue.isNotEmpty())) {
            finish()
        }
    }
    override fun onDestroy() {
        if (!isChangingConfigurations) {
            if (ticket == ScreenFrame.owner) {
                ScreenFrame.clear()
                stopService(Intent(this, ScreenFrameService::class.java))
            }
            home.service?.suspendBall(false)
        }
        super.onDestroy()
    }

    private fun endVoice() {
        press?.finish(false)
        press = null
        voiceJob?.cancel()
        voiceJob = null
        voiceMode = ""
    }

    @Composable
    private fun VoicePanel(thread: ChatThread?, free: Boolean, submit: (String) -> Boolean) {
        val local = speechMode == SpeechMode.Local
        val system = speechMode == SpeechMode.System
        var stage by remember { mutableStateOf("正在检查转写模型…") }
        var destination by remember { mutableStateOf<org.json.JSONObject?>(null) }
        var accepted by remember { mutableStateOf(false) }
        val prefs = livePrefs()
        LaunchedEffect(home.status) {
            if (home.status !is CoreStatus.Ready) return@LaunchedEffect
            if (local || system) {
                accepted = true
                if (!permission) microphone.launch(Manifest.permission.RECORD_AUDIO)
                return@LaunchedEffect
            }
            try {
                val target = mediaRequest(home.path, chatRequest("capture_target", "purpose" to "stt"))
                destination = target
                accepted = prefs.getString("speech_destination", "") == target.toString()
                if (accepted && !permission) microphone.launch(Manifest.permission.RECORD_AUDIO)
            } catch (e: Exception) { issue = chatError(e); voiceMode = "" }
        }
        val gesture = if (free) null else press
        LaunchedEffect(accepted, permission, thread, thread?.ready, thread?.loading, gesture) {
            if (!accepted || !permission || thread == null || !thread.ready || thread.loading) return@LaunchedEffect
            if (!free && gesture?.held != true) {
                stage = "准备完成，请重新按住说话。"
                return@LaunchedEffect
            }
            val job = currentCoroutineContext().job
            voiceJob = job
            val offline = if (local) LocalSpeech() else null
            AvatarSound.beginConversation(job)
            try {
                if (free && offline != null) {
                    stage = "正在加载本地中文模型，首次使用需要解压…"
                    offline.prepare(applicationContext)
                }
                suspend fun recognizeMessage(): String {
                    stage = if (free) "正在听…" else "正在听 · 松开发送"
                    if (system) return systemSpeech(this@QuickChatActivity, checkNotNull(gesture)).trim()
                    val audio = NanoWhisper.record(gesture, prefs) {
                        if (free) stage = "正在听 · 停顿 2 秒后发送"
                    }
                    stage = if (local) "正在本地转写…" else "正在在线转写…"
                    if (!free) offline?.prepare(applicationContext)
                    return if (offline != null) offline.transcribe(audio) else {
                        val target = checkNotNull(destination) { "请重新确认在线转写模型。" }
                        val request = withContext(Dispatchers.Default) {
                            chatRequest("media_stt", "purpose" to "stt", "target" to target,
                                "data" to Base64.encodeToString(audio, Base64.NO_WRAP))
                        }
                        mediaRequest(home.path, request).getString("text")
                    }
                }
                do {
                    check(thread === home.thread && thread.ready && !thread.loading && thread.turn == null &&
                        thread.images.isEmpty() && thread.draft.isBlank()) { "请先处理当前会话的草稿或等待回复。" }
                    val result = recognizeMessage()
                    currentCoroutineContext().ensureActive()
                    if (voiceMode.isEmpty() || isFinishing || result.isBlank() || !submit(result)) break
                    val id = thread.turn ?: break
                    stage = "等待回复 · 已暂停收音"
                    while (thread.turn == id) delay(100)
                    if (thread.error != null) break
                    readVoiceReply(applicationContext, thread, id) { stage = "$it · 已暂停收音" }
                    delay(300)
                } while (free)
                voiceMode = ""
            } catch (e: CancellationException) { throw e }
            catch (_: LinkageError) {
                issue = "此设备无法加载本地语音识别库，录音未上传。"
                voiceMode = ""
            } catch (e: Exception) { issue = chatError(e); voiceMode = "" }
            finally {
                AvatarSound.endConversation(job)
                if (voiceJob === job) voiceJob = null
                if (offline != null) withContext(NonCancellable + Dispatchers.IO) { offline.close() }
            }
        }
        val target = destination
        val input = when { local -> "本地中文"; system -> "系统识别"; else -> "NanoWhisper 在线" }
        Text((if (free) "自由语音" else "语音") + " · $input", fontWeight = FontWeight.Bold)
        if (local) Text("录音不上传，识别后的文字自动发给当前会话。", color = chatMuted)
        if (target != null) {
            Text("录音将发送到 ${target.string("provider")} · ${target.string("model")} 转写，文字自动发给当前会话。", color = chatMuted)
            if (!accepted && thread != null) Button(onClick = {
                prefs.edit().putString("speech_destination", target.toString()).apply()
                accepted = true
                if (!permission) microphone.launch(Manifest.permission.RECORD_AUDIO)
            }) { Text(if (free) "允许并开始说话" else "允许在线转写") }
        }
        if (target == null || accepted) Text(if (thread == null) "等待当前会话…" else stage)
        OutlinedButton(onClick = ::endVoice) { Text("结束语音") }
    }

    @Composable
    private fun Panel(thread: ChatThread?) {
        val scope = rememberCoroutineScope()
        var text by rememberSaveable { mutableStateOf("") }
        var importing by remember { mutableStateOf(false) }
        val bytes = ScreenFrame.bytes
        val available = thread != null && thread.ready && thread.turn == null && !thread.loading && !importing
        fun send(message: String, image: String? = null): Boolean {
            if (image==null) launchQuery(message)?.let {
                showAppPicker(it); finish(); return true
            }
            if (thread == null || thread !== home.thread || thread.turn != null || !thread.ready || thread.loading ||
                thread.stopping || thread.appending || thread.draft.isNotBlank() || thread.images.isNotEmpty()) {
                issue = "当前会话有草稿或正在处理消息，请先回到应用处理。"
                return false
            }
            issue = ""
            thread.draft = message
            if (image != null) thread.images = listOf(image)
            thread.submit()
            return thread.turn != null
        }
        Box(Modifier.fillMaxSize().background(Color.Black.copy(alpha = .32f)).safeDrawingPadding().imePadding().padding(16.dp),
            contentAlignment = Alignment.Center) {
            Surface(Modifier.widthIn(max = 440.dp).fillMaxWidth(), shape = MaterialTheme.shapes.extraLarge) {
                Column(Modifier.verticalScroll(rememberScrollState()).padding(18.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text("大肥鱼 · 当前会话", Modifier.weight(1f), fontWeight = FontWeight.Bold)
                        TextButton(onClick = { finish() }) { Text("关闭") }
                    }
                    if (thread == null) Text("请先打开大肥鱼之家并选择会话。")
                    else {
                        Text(if (thread.turn != null) thread.answer.ifBlank { "正在回复…" }
                            else thread.history.lastOrNull { it.role == "assistant" }?.text?.replace(replyVoiceMarker, " [语音]") ?: "想聊点什么？",
                            Modifier.heightIn(max = 180.dp).verticalScroll(rememberScrollState()))
                        thread.error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                        if (thread.turn != null) TextButton(onClick = thread::stop) { Text("停止生成") }
                    }
                    if (bytes != null) {
                        val preview = remember(bytes) { BitmapFactory.decodeByteArray(bytes, 0, bytes.size, BitmapFactory.Options().apply { inSampleSize = 2 }) }
                        if (preview != null) Image(preview.asImageBitmap(), "待发送的截图", Modifier.fillMaxWidth().height(175.dp))
                        Text("确认后将截图发给当前会话的识图模型。", color = chatMuted)
                    }
                    if (ScreenFrame.issue.isNotBlank()) Text(ScreenFrame.issue, color = MaterialTheme.colorScheme.error)
                    if (issue.isNotBlank()) Text(issue, color = MaterialTheme.colorScheme.error)
                    if (voiceMode.isNotEmpty()) key(voiceMode) {
                        VoicePanel(thread, voiceMode == "free") { message ->
                            if (text.isBlank() && send(message)) true
                            else { text = listOf(text, message).filter(String::isNotBlank).joinToString(" "); false }
                        }
                    }
                    OutlinedTextField(text, { text = it }, Modifier.fillMaxWidth(), enabled = !importing && voiceMode.isEmpty(), maxLines = 4,
                        placeholder = { Text(if (bytes != null) "请帮我分析这张截图" else "输入消息") })
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                        TextButton(onClick = { startActivity(Intent(this@QuickChatActivity, MainActivity::class.java)); finish() }) { Text("打开应用") }
                        if (bytes == null && voiceMode != "free") {
                            val canPress by rememberUpdatedState(available && voiceJob == null)
                            Text("按住说话", Modifier.pointerInput(Unit) {
                                awaitEachGesture {
                                    val down = awaitFirstDown()
                                    if (!canPress || voiceJob != null) return@awaitEachGesture
                                    down.consume()
                                    val gesture = VoicePress()
                                    press = gesture
                                    if (voiceMode.isEmpty()) listen(false)
                                    try {
                                        while (true) {
                                            val change = awaitPointerEvent().changes.singleOrNull() ?: break
                                            if (change.id != down.id || change.isConsumed) break
                                            change.consume()
                                            if (!change.pressed) { gesture.finish(true); break }
                                        }
                                    } finally { gesture.finish(false) }
                                }
                            }.padding(horizontal = 8.dp, vertical = 14.dp),
                                color = if (canPress) MaterialTheme.colorScheme.primary else chatMuted)
                        }
                        val launchOnly = bytes==null && launchQuery(text)!=null
                        Button(enabled = (available || launchOnly) && voiceMode.isEmpty() && (text.isNotBlank() || bytes != null), onClick = {
                            if (bytes == null) { if (send(text)) text = "" }
                            else if (thread != null) scope.launch {
                                importing = true
                                try {
                                    val request = withContext(Dispatchers.Default) { chatRequest("media_import", "session" to thread.sessionId,
                                        "mime" to "image/jpeg", "data" to Base64.encodeToString(bytes, Base64.NO_WRAP)) }
                                    val image = mediaRequest(home.path, request).getString("id")
                                    if (send(text.ifBlank { "请帮我分析这张截图" }, image)) {
                                        text = ""; mode = "chat"; ScreenFrame.clear()
                                    }
                                } catch (e: Exception) { issue = chatError(e) } finally { importing = false }
                            }
                        }) { Text(if (launchOnly) "打开" else if (bytes == null) "发送" else "发送截图") }
                    }
                }
            }
        }
    }
}
