package com.blueorca.home

import android.content.Intent
import android.graphics.BitmapFactory
import android.media.projection.MediaProjectionManager
import android.os.Bundle
import android.speech.RecognizerIntent
import android.speech.tts.TextToSpeech
import android.util.Base64
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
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
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.*
import java.util.UUID

class QuickChatActivity : ComponentActivity() {
    private val home get() = (application as OrcaApplication).home
    private var mode by mutableStateOf("")
    private var issue by mutableStateOf("")
    private var spoken by mutableStateOf("")
    private var speakTurn by mutableStateOf<String?>(null)
    private var speaker: TextToSpeech? = null
    private var speechReady by mutableStateOf(false)
    private var ticket = ""
    private var recognizing = false
    private val recognize = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        recognizing = false
        mode = "chat"
        spoken = if (result.resultCode == RESULT_OK)
            result.data?.getStringArrayListExtra(RecognizerIntent.EXTRA_RESULTS)?.firstOrNull()?.trim().orEmpty() else ""
        if (spoken.isBlank()) issue = "没有识别到语音，可重新说话或输入文字。"
    }
    private val capture = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        if (result.resultCode != RESULT_OK || result.data == null) { finish(); return@registerForActivityResult }
        try {
            startForegroundService(Intent(this, ScreenFrameService::class.java).putExtra("consent", result.data).putExtra("ticket", ticket))
        } catch (_: RuntimeException) { ScreenFrame.issue = "系统未允许截图，请重新尝试。" }
    }
    private fun listen() {
        issue = ""
        speaker?.stop()
        speakTurn = null
        if (speaker == null) speaker = TextToSpeech(this) { status ->
            speechReady = status == TextToSpeech.SUCCESS
            if (!speechReady) issue = "系统朗读不可用，回复将显示为文字。"
        }
        try {
            recognizing = true
            recognize.launch(Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH)
                .putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
                .putExtra(RecognizerIntent.EXTRA_PROMPT, "对大肥鱼说话 · 识别完成后发送"))
        } catch (_: RuntimeException) { recognizing = false; mode = "chat"; issue = "手机没有可用的语音识别服务，请输入文字。" }
    }
    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        home.start()
        home.service?.suspendBall(true)
        ticket = state?.getString("ticket") ?: UUID.randomUUID().toString()
        recognizing = state?.getBoolean("recognizing") ?: false
        mode = state?.getString("mode") ?: intent.getStringExtra("mode").orEmpty()
        if (mode == "capture" && state != null && ticket != ScreenFrame.owner) { finish(); return }
        if (state == null) when (mode) {
            "voice" -> listen()
            "capture" -> {
                ScreenFrame.clear(); ScreenFrame.owner = ticket
                try { capture.launch(requireNotNull(getSystemService(MediaProjectionManager::class.java)).createScreenCaptureIntent()) }
                catch (_: RuntimeException) { ScreenFrame.issue = "此设备不支持系统截图授权。" }
            }
        }
        setContent {
            MaterialTheme(colorScheme = palette) {
                if (mode == "chat" || ScreenFrame.bytes != null || ScreenFrame.issue.isNotEmpty()) {
                    Panel(home.thread)
                    if (!home.visible) ApprovalDialog(home.path, false)
                }
            }
        }
    }
    override fun onSaveInstanceState(outState: Bundle) {
        outState.putString("ticket", ticket); outState.putString("mode", mode)
        outState.putBoolean("recognizing", recognizing)
        super.onSaveInstanceState(outState)
    }
    override fun onStop() {
        super.onStop()
        if (!isChangingConfigurations && !recognizing && (mode == "chat" || ScreenFrame.bytes != null || ScreenFrame.issue.isNotEmpty())) {
            finish()
        }
    }
    override fun onDestroy() {
        speaker?.shutdown()
        if (!isChangingConfigurations) {
            if (ticket == ScreenFrame.owner) {
                ScreenFrame.clear()
                stopService(Intent(this, ScreenFrameService::class.java))
            }
            home.service?.suspendBall(false)
        }
        super.onDestroy()
    }

    @Composable
    private fun Panel(thread: ChatThread?) {
        val scope = rememberCoroutineScope()
        var text by rememberSaveable { mutableStateOf("") }
        var importing by remember { mutableStateOf(false) }
        val bytes = ScreenFrame.bytes
        val available = thread != null && thread.ready && thread.turn == null && !thread.loading && !importing
        fun send(message: String, image: String? = null, read: Boolean = false): Boolean {
            if (thread == null || thread !== home.thread || thread.turn != null || !thread.ready || thread.loading ||
                thread.stopping || thread.appending || thread.draft.isNotBlank() || thread.images.isNotEmpty()) {
                issue = "当前会话有草稿或正在处理消息，请先回到应用处理。"
                return false
            }
            issue = ""
            thread.draft = message
            if (image != null) thread.images = listOf(image)
            thread.submit()
            speakTurn = if (read) thread.turn else null
            return thread.turn != null
        }
        LaunchedEffect(spoken) {
            if (spoken.isNotBlank()) {
                val message = spoken
                spoken = ""
                if (bytes != null || text.isNotBlank() || !send(message, read = true)) text = listOf(text, message).filter { it.isNotBlank() }.joinToString(" ")
            }
        }
        LaunchedEffect(thread?.turn, speakTurn, speechReady) {
            val id = speakTurn ?: return@LaunchedEffect
            if (thread != null && thread.turn == null && speechReady) {
                speakTurn = null
                val reply = thread.history.lastOrNull { it.turnId == id && it.role == "assistant" }?.text
                if (!reply.isNullOrBlank()) speaker?.speak(reply.take(TextToSpeech.getMaxSpeechInputLength()), TextToSpeech.QUEUE_FLUSH, null, id)
            }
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
                            else thread.history.lastOrNull { it.role == "assistant" }?.text ?: "想聊点什么？",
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
                    OutlinedTextField(text, { text = it }, Modifier.fillMaxWidth(), enabled = !importing, maxLines = 4,
                        placeholder = { Text(if (bytes != null) "请帮我分析这张截图" else "输入消息") })
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                        TextButton(onClick = { startActivity(Intent(this@QuickChatActivity, MainActivity::class.java)); finish() }) { Text("打开应用") }
                        if (bytes == null) TextButton(onClick = ::listen, enabled = available) { Text("语音") }
                        Button(enabled = available && (text.isNotBlank() || bytes != null), onClick = {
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
                        }) { Text(if (bytes == null) "发送" else "发送截图") }
                    }
                }
            }
        }
    }
}
