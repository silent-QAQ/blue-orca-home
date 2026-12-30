package com.blueorca.home

import android.Manifest
import android.app.*
import android.content.*
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.Bundle
import android.os.IBinder
import android.provider.Settings
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import kotlinx.coroutines.*
import org.json.JSONArray
import org.json.JSONObject

class BallVoiceService : Service() {
    companion object {
        private var current: BallVoiceService? = null
        internal var launching: CompletableDeferred<Unit>? = null
        internal val running get() = current != null
        internal fun owns(id: String?) = id != null && current?.turnId == id
        internal fun stop() { current?.end() }
        internal fun tap() {
            val service = current ?: return
            val consent = service.consent
            if (consent == null) service.end() else consent.complete(Unit)
        }
    }

    private val home get() = (application as OrcaApplication).home
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var ball: FloatingBall? = null
    private var temporary = false
    private var consent: CompletableDeferred<Unit>? = null
    private var turnId: String? = null
    private var owner: ChatThread? = null
    private var session: Job? = null
    private val screenOff = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) = end()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        registerReceiver(screenOff, IntentFilter(Intent.ACTION_SCREEN_OFF))
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == "stop") {
            end()
            return START_NOT_STICKY
        }
        if (running) return START_NOT_STICKY
        val ready = launching
        if (ready == null) { stopSelf(); return START_NOT_STICKY }
        val free = intent?.getBooleanExtra("free", false) == true
        try {
            check(canNotify() && Settings.canDrawOverlays(this) &&
                checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED)
            val channel = "active_tasks"
            requireNotNull(getSystemService(NotificationManager::class.java)).createNotificationChannel(
                NotificationChannel(channel, "后台任务", NotificationManager.IMPORTANCE_LOW))
            val stop = PendingIntent.getService(this, 705, Intent(this, BallVoiceService::class.java)
                .setAction("stop"), PendingIntent.FLAG_IMMUTABLE)
            val notification = Notification.Builder(this, channel)
                .setSmallIcon(R.drawable.orca).setOngoing(true)
                .setContentTitle(if (free) "大肥鱼 · 自由语音" else "大肥鱼 · 语音对话")
                .setContentText("点按悬浮球或此通知结束语音")
                .setContentIntent(stop).setDeleteIntent(stop).build()
            if (Build.VERSION.SDK_INT >= 30) startForeground(705, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE)
            else startForeground(705, notification)
            current = this
            home.start()
            val surface = home.service?.voiceBall() ?: run {
                check(home.service == null || home.serviceTasks() and BackgroundTask.Ball.bit == 0)
                temporary = true
                FloatingBall(this, home).also { it.show() }
            }
            ball = surface
            val press = if (free) null else surface.pendingPress(intent?.getLongExtra("press", 0L) ?: 0L)
            if (!free && press == null) {
                ready.complete(Unit)
                end()
                return START_NOT_STICKY
            }
            surface.voiceState(true)
            ready.complete(Unit)
            session = scope.launch(start = CoroutineStart.LAZY) { converse(surface, press) }
            session?.start()
        } catch (_: RuntimeException) {
            ready.completeExceptionally(IllegalStateException("无法启动语音"))
            end()
        }
        return START_NOT_STICKY
    }

    private suspend fun conversation(): ChatThread {
        while (home.status is CoreStatus.Loading) delay(80)
        check(home.status is CoreStatus.Ready) { "请打开应用完成初始化。" }
        if (home.thread == null && home.lastSession.isNotBlank()) {
            val snapshot = mediaRequest(home.path, chatRequest("snapshot"))
            val session = snapshot.getJSONArray("sessions").rows {
                ChatSession(it.getString("id"), it.string("title"), it.string("persona_id"), it.flag("isolated"))
            }.find { it.id == home.lastSession }
            if (home.thread == null && session != null) home.select(session, false)
        }
        val thread = checkNotNull(home.thread) { "请先在应用中选择会话。" }
        while (thread.loading) delay(80)
        return thread
    }

    private fun checkSession(thread: ChatThread) {
        check(thread === home.thread && thread.ready && !thread.loading && thread.turn == null &&
            !thread.stopping && !thread.appending && thread.images.isEmpty() && thread.draft.isBlank()) {
            "当前会话已切换、有草稿或正在回复，请回到应用处理。"
        }
    }

    private suspend fun onlineTarget(view: FloatingBall): JSONObject {
        val target = mediaRequest(home.path, chatRequest("capture_target", "purpose" to "stt"))
        val prefs = livePrefs()
        if (prefs.getString("speech_destination", "") != target.toString()) {
            val answer = CompletableDeferred<Unit>()
            consent = answer
            try {
                view.subtitle("点球同意将录音发给 ${target.string("provider").take(20)} · ${target.string("model").take(28)}，长按取消", 15000)
                check(withTimeoutOrNull(15000) { answer.await() } != null) { "未确认在线转写，已结束。" }
                prefs.edit().putString("speech_destination", target.toString()).apply()
                view.clearSubtitle()
            } finally { consent = null }
        }
        return target
    }

    private suspend fun converse(view: FloatingBall, press: VoicePress?) {
        val free = press == null
        val mode = livePrefs().captureMode(free)
        val offline = if (mode == SpeechMode.Local) LocalSpeech() else null
        val conversationJob = currentCoroutineContext().job
        AvatarSound.beginConversation(conversationJob)
        try {
            view.subtitle("准备语音…", 2000)
            val commands = livePrefs().getBoolean("open_commands",false) && PhoneAssistantService.connected!=null
            if (!commands) { owner=conversation(); checkSession(checkNotNull(owner)) }
            val target = if (mode == SpeechMode.Online) onlineTarget(view) else null
            check(press?.held != false) { "准备完成，请重新按住说话。" }
            if (free) offline?.prepare(applicationContext)
            var first = true
            do {
                owner?.let(::checkSession)
                check(Settings.canDrawOverlays(this) && canNotify() &&
                    getSystemService(KeyguardManager::class.java)?.isKeyguardLocked == false) { "语音已结束。" }
                if (first) { view.clearSubtitle(); first = false }
                view.voiceState(true, recording = true)
                val text = if (mode == SpeechMode.System) {
                    systemSpeech(this, checkNotNull(press), view::level)
                } else {
                    val audio = NanoWhisper.record(press, livePrefs(), view::level) { view.clearSubtitle() }
                    view.voiceState(true)
                    if (!free) offline?.prepare(applicationContext)
                    if (offline != null) offline.transcribe(audio) else {
                        val request = withContext(Dispatchers.Default) {
                            chatRequest("media_stt", "purpose" to "stt", "target" to checkNotNull(target),
                                "data" to android.util.Base64.encodeToString(audio, android.util.Base64.NO_WRAP))
                        }
                        mediaRequest(home.path, request).getString("text")
                    }
                }.trim()
                currentCoroutineContext().ensureActive()
                view.voiceState(true)
                check(text.isNotEmpty()) { "没有听清，请再试一次。" }
                launchQuery(text)?.let { name ->
                    showAppPicker(name)
                    return
                }
                val thread = owner ?: conversation().also { owner=it }
                checkSession(thread)
                view.subtitle(text, paginate = true)
                thread.draft = text
                thread.submit()
                val id = checkNotNull(thread.turn) { "消息已留在输入框，请回到应用处理。" }
                turnId = id
                val started = android.os.SystemClock.elapsedRealtime()
                var nextPoll = started + 1200
                while (thread.turn == id) {
                    delay(100)
                    val now = android.os.SystemClock.elapsedRealtime()
                    if (!home.visible && now >= nextPoll && thread.turn == id) {
                        val approvals = JSONArray(orcaCall(home.path, chatRequest("approvals")))
                        if ((0 until approvals.length()).any { approvals.optJSONObject(it)?.string("session_id") == thread.sessionId })
                            view.subtitle("请回到大肥鱼之家确认工具请求", 3500)
                        nextPoll = now + 2500
                    }
                }
                turnId = null
                thread.error?.let { error(it) }
                check(thread === home.thread) { "会话已切换。" }
                val reply = thread.history.lastOrNull { it.turnId == id && it.role == "assistant" }?.text
                    ?: error("未读取到本轮回复。")
                delay((1200 - (android.os.SystemClock.elapsedRealtime() - started)).coerceAtLeast(0L))
                view.subtitle(replyPlainText(reply).ifBlank { "语音回复" }, 6500, paginate = true)
                readVoiceReply(applicationContext, thread, id) { view.voiceDescription(it) }
                delay(300)
            } while (free)
        } catch (e: CancellationException) { throw e }
        catch (_: LinkageError) { view.subtitle("本地语音库不可用，请检查识别设置。") }
        catch (e: Exception) { view.subtitle(chatError(e), 5500) }
        finally {
            AvatarSound.endConversation(conversationJob)
            try {
                if (currentCoroutineContext().isActive) {
                    if (temporary) {
                        view.voiceState(true)
                        delay(6800)
                    }
                    end(clear = false)
                }
            } finally {
                if (offline != null) withContext(NonCancellable + Dispatchers.IO) { offline.close() }
            }
        }
    }

    private fun end(clear: Boolean = true) {
        if (current === this) current = null
        val view = ball
        ball = null
        session?.cancel()
        session = null
        owner?.let { if (turnId != null && it.turn == turnId) it.stop() }
        owner = null
        turnId = null
        view?.voiceState(false)
        if (clear) view?.clearSubtitle()
        if (temporary) view?.close()
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    override fun onConfigurationChanged(newConfig: android.content.res.Configuration) {
        super.onConfigurationChanged(newConfig)
        if (temporary) ball?.collapse()
    }

    override fun onDestroy() {
        if (current === this) end()
        scope.cancel()
        unregisterReceiver(screenOff)
        super.onDestroy()
    }
}

internal suspend fun systemSpeech(context: Context, press: VoicePress, onLevel: (Float) -> Unit = {}): String {
    check(press.held) { "请重新按住说话。" }
    check(SpeechRecognizer.isRecognitionAvailable(context)) { "系统识别不可用，请切换为本地中文。" }
    val recognizer = SpeechRecognizer.createSpeechRecognizer(context)
    val answer = CompletableDeferred<String>()
    try {
        recognizer.setRecognitionListener(object : RecognitionListener {
            override fun onReadyForSpeech(params: Bundle?) = Unit
            override fun onBeginningOfSpeech() = Unit
            override fun onRmsChanged(rmsdB: Float) {
                if (!answer.isCompleted) onLevel((rmsdB / 10f).coerceIn(0f, 1f))
            }
            override fun onBufferReceived(buffer: ByteArray?) = Unit
            override fun onEndOfSpeech() = onLevel(0f)
            override fun onPartialResults(partialResults: Bundle?) = Unit
            override fun onEvent(eventType: Int, params: Bundle?) = Unit
            override fun onError(error: Int) {
                answer.completeExceptionally(IllegalStateException("系统语音识别失败（$error），请重试或切换为本地中文。"))
            }
            override fun onResults(results: Bundle?) {
                answer.complete(results?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull().orEmpty())
            }
        })
        recognizer.startListening(Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH)
            .putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
            .putExtra(RecognizerIntent.EXTRA_SPEECH_INPUT_COMPLETE_SILENCE_LENGTH_MILLIS, 60_000L)
            .putExtra(RecognizerIntent.EXTRA_SPEECH_INPUT_POSSIBLY_COMPLETE_SILENCE_LENGTH_MILLIS, 60_000L))
        return withTimeoutOrNull(60_000) {
            press.awaitRelease()
            if (!answer.isCompleted) recognizer.stopListening()
            answer.await()
        } ?: error("系统语音识别超时。")
    } finally {
        answer.cancel()
        recognizer.destroy()
    }
}
