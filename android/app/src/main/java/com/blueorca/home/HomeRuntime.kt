package com.blueorca.home

import android.app.Application
import android.content.Context
import android.content.Intent
import android.net.ConnectivityManager
import android.net.Network
import androidx.compose.runtime.*
import kotlinx.coroutines.*
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import org.json.JSONObject
import java.util.concurrent.atomic.AtomicReference

class OrcaApplication : Application() {
    override fun onCreate() {
        super.onCreate()
        Performance.initialize(this)
        OffscreenBrowser.app = this
        LinuxTools.app = this
        if (android.os.Build.VERSION.SDK_INT < 28 || Application.getProcessName() == packageName) livePrefs().upgradeFishMoves()
    }
    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        if (level >= 10) Performance.trim(level != android.content.ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN)
    }

    override fun onLowMemory() {
        super.onLowMemory()
        Performance.trim(true)
    }

    internal val home by lazy { HomeRuntime(this) }
}

internal enum class BackgroundTask(val bit: Int, val label: String) {
    Chat(1, "后台继续生成"), Channel(2, "后台保持 OneBot 在线"),
    KeepAlive(4, "空闲时保持后台服务"), Ball(8, "显示悬浮球"), Plans(16, "执行长期计划")
}

// One owner per process. Only the active conversation and an integer policy survive activity recreation.
// Never persist pending text, tool decisions, credentials or a request that could be replayed.
internal class HomeRuntime(private val app: Application) {
    val path = app.filesDir.resolve("blue-orca-home").absolutePath
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val prefs = app.getSharedPreferences("mobile_runtime", Context.MODE_PRIVATE)
    private val livePrefs = app.getSharedPreferences("live2d", Context.MODE_PRIVATE)
    private var started = false
    private var exiting = false
    var status by mutableStateOf<CoreStatus>(CoreStatus.Loading)
        private set
    var visible by mutableStateOf(false)
        private set
    var notice by mutableStateOf<String?>(null)
    var lastSession = prefs.getString("session", null).orEmpty()
        private set
    private var current: ChatSession? = null
    var thread by mutableStateOf<ChatThread?>(null)
        private set
    private var threadJob: Job? = null
    private var policy by mutableIntStateOf(prefs.getInt("background", 0))
    private var lastLive = 0
    private var serviceFailed = false
    var notificationAllowed by mutableStateOf(false)
        private set
    private var requested by mutableIntStateOf(0)
    internal var service: OrcaForegroundService? = null
    private val serviceIntent get() = Intent(app, OrcaForegroundService::class.java)
    private val channelLock = Mutex()
    private var monitor: Job? = null
    private var planMonitor: Job? = null
    private var planTurn: AtomicReference<String?>? = null
    private var plansStopped = false
    private var planStateVersion = 0L
    private val planWake = Channel<Unit>(Channel.CONFLATED)
    private var foregroundStatusJob: Job? = null
    var channelSnapshot by mutableStateOf(JSONObject())
        private set
    val channelRunning get() = channelSnapshot.optBoolean("running")
    private var channelStarting = false
    private var channelStopping = false
    private var networkCallback: ConnectivityManager.NetworkCallback? = null
    private var checkingGithubUpdate = false
    private var ballHidden = false
    fun hideBall() {
        ballHidden = true
        syncService()
    }

    fun restoreBall() {
        ballHidden = false
        notificationAllowed = app.canNotify()
        if (status is CoreStatus.Ready && visible) syncService()
    }

    fun start() {
        exiting = false
        if (started) return
        started = true
        scope.launch {
            status = CoreStatus.Loading
            val result = withContext(Dispatchers.IO) { initializeHome(path) }
            if (result !is CoreStatus.Ready) started = false
            else if (prefs.getBoolean("unfinished", false)) {
                notice = "上次运行中断，已从本机读取历史。未完成的对话和工具不会自动重试，渠道需手动启动。"
            }
            status = result
            if (result is CoreStatus.Ready && visible) {
                syncService()
                checkGithubUpdate()
                refreshChannelStatus()
                refreshPlanState()
            }
        }
    }

    // Recovery is complete only after the chat snapshot has been read and the
    // persisted session has either been rebound or replaced with a valid one.
    // Keeping the marker until then makes a failed storage read explainable on
    // the next launch instead of silently losing the recovery notice.
    internal fun completeRecovery() {
        if (lastLive != 0 || !prefs.getBoolean("unfinished", false)) return
        prefs.edit().remove("unfinished").apply()
    }

    var agentThread by mutableStateOf<ChatThread?>(null)
        private set
    private var agentJob: Job? = null
    private var designTurn by mutableStateOf<String?>(null)
    val designing get() = designTurn != null
    var designResult by mutableStateOf<DesignResult?>(null)
        private set
    private val generating get() = thread?.turn != null || agentThread?.turn != null || designing

    fun selectAgent(id: String?) {
        if (agentThread?.turn != null || agentThread?.sessionId == id) return
        agentJob?.cancel()
        agentThread = null
        if (id == null || !id.startsWith("agent:")) return
        val job = SupervisorJob(scope.coroutineContext.job)
        agentJob = job
        agentThread = ChatThread(path, id, CoroutineScope(scope.coroutineContext + job), {
            syncService()
        }).also { it.load() }
    }

    fun design(avatar: String, goal: String, catalog: AvatarCatalog) {
        if (designing || goal.isBlank() || livePrefs.avatarId() != avatar) return
        val turnId = java.util.UUID.randomUUID().toString()
        designResult = null
        designTurn = turnId
        syncService()
        scope.launch {
            try {
                val response = JSONObject(orcaCall(path, chatRequest("avatar_design", "turn_id" to turnId,
                    "avatar_id" to avatar, "goal" to goal, "text" to AvatarDesignApi.prompt(catalog, goal))))
                designResult = DesignResult(avatar, goal, response.getString("content"), response.getString("session_id"))
            } catch (e: Exception) {
                designResult = DesignResult(avatar, goal, error = chatError(e))
            } finally {
                designTurn = null
                syncService()
            }
        }
    }

    fun stopDesign() {
        val id = designTurn ?: return
        scope.launch {
            while (designTurn == id) {
                withContext(Dispatchers.IO) { stopTurn(id) }
                delay(150)
            }
        }
    }

    fun clearDesign() { designResult = null }

    fun select(session: ChatSession?, refresh: Boolean) {
        if (session != null && (session.id.startsWith("design:") || session.id.startsWith("agent:"))) return
        val previous = current
        if (previous != null && session != null && previous.id == session.id && previous.persona == session.persona && previous.isolated == session.isolated) {
            if (refresh) thread?.load()
            return
        }
        if (thread?.turn != null) return
        forgetConversation()
        current = session
        if (session == null) {
            lastSession = ""
            prefs.edit().remove("session").apply()
            return
        }
        lastSession = session.id
        prefs.edit().putString("session", session.id).apply()
        val job = SupervisorJob(scope.coroutineContext.job)
        threadJob = job
        thread = ChatThread(path, session.id, CoroutineScope(scope.coroutineContext + job), { active ->
            watchNetwork(active)
            syncService()
            if (!active && exiting) forgetConversation()
        }, avatarActions = { if (livePrefs.getBoolean("enabled", true) || AvatarBubble.wallpaperVisible)
            livePrefs.actions().filter { it.enabled }.take(32).map { it.id } else emptyList() },
            onAvatarAction = { action -> livePrefs.trigger(action) },
            onReply = { if (livePrefs.getBoolean("bubble",true)) AvatarBubble.show(it) }
        ).also { it.load() }
    }

    private fun forgetConversation() {
        AvatarBubble.clear()
        threadJob?.cancel()
        threadJob = null
        thread = null
        current = null
    }

    fun foreground() {
        visible = true
        exiting = false
        plansStopped = false
        ballHidden = false
        serviceFailed = false
        notificationAllowed = app.canNotify()
        if (status is CoreStatus.Ready) {
            syncService()
            refreshPlanState()
            checkGithubUpdate()
            // Re-read the channel after returning from background or process recreation.
            // The socket may have closed while the last in-memory snapshot still said running.
            foregroundStatusJob?.cancel()
            val wasRunning = channelRunning
            foregroundStatusJob = scope.launch {
                try {
                    channel(chatRequest("channel_status"))
                    if (wasRunning && !channelRunning && !channelStopping) {
                        notice = notice ?: "OneBot 已停止，请在消息渠道页面手动启动。"
                    }
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    if (wasRunning) notice = notice ?: "暂时无法读取 OneBot 状态，请在消息渠道页面刷新。"
                }
            }
        }
    }

    private fun checkGithubUpdate() {
        val settings = app.getSharedPreferences("github_updates", Context.MODE_PRIVATE)
        if (!settings.getBoolean("auto_check", true) || checkingGithubUpdate || UpdateDownload.state.value.busy) return
        val now = System.currentTimeMillis()
        if (now - settings.getLong("last_check", 0L) < 24L * 60 * 60 * 1000) return
        checkingGithubUpdate = true
        scope.launch {
            try {
                val update = withContext(Dispatchers.IO) {
                    GithubUpdate.latest()
                }
                settings.edit().putLong("last_check", System.currentTimeMillis()).apply()
                if (update.versionCode > GithubUpdate.currentVersion(app)) {
                    notice = notice ?: "GitHub 有新版本 ${update.versionName}，可在设置页获取。"
                }
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                // Network availability is optional; the Settings page always has an explicit retry.
            } finally { checkingGithubUpdate = false }
        }
    }

    fun background() {
        visible = false
        foregroundStatusJob?.cancel()
        foregroundStatusJob = null
        val allowed = if (app.canNotify()) requested else 0
        if (allowed and BackgroundTask.Plans.bit == 0) {
            stopPlanMonitor()
            syncService()
        }
        if (allowed and BackgroundTask.Chat.bit == 0 && thread?.turn != null && !BallVoiceService.owns(thread?.turn)) {
            notice = "未启用后台生成，已请求停止本轮。已提交的消息仍保存在本机。"
            thread?.stop()
        }
        if (allowed and BackgroundTask.Chat.bit == 0) {
            agentThread?.stop()
            stopDesign()
        }
        if (allowed and BackgroundTask.Channel.bit == 0 && (channelRunning || channelStarting)) {
            notice = "未启用后台渠道，已请求停止 OneBot。返回后可手动启动。"
            stopChannel()
        }
    }

    fun exit() {
        exiting = true
        stopAll()
        if (thread?.turn == null) forgetConversation()
    }

    fun stopAll() {
        plansStopped = true
        stopPlanMonitor()
        BallVoiceService.stop()
        CompanionService.stop()
        PhoneAssistantService.connected?.stopControl()
        hideBall()
        agentThread?.stop()
        stopDesign()
        thread?.stop()
        stopChannel()
        if (enabled(BackgroundTask.KeepAlive)) {
            policy = policy and BackgroundTask.KeepAlive.bit.inv()
            prefs.edit().putInt("background", policy).apply()
        }
        syncService()
    }

    fun enabled(task: BackgroundTask) = policy and task.bit != 0

    internal fun planChanged(hasPlans: Boolean) {
        planStateVersion++
        policy = if (hasPlans) policy or BackgroundTask.Plans.bit else policy and BackgroundTask.Plans.bit.inv()
        prefs.edit().putInt("background", policy).apply()
        if (hasPlans) startPlanMonitor() else stopPlanMonitor()
        planWake.trySend(Unit)
        syncService()
    }

    private fun refreshPlanState() {
        scope.launch {
            val version = planStateVersion
            try {
                val state = withContext(Dispatchers.IO) {
                    JSONObject(orcaCall(path, chatRequest("has_plans")))
                }
                if (planStateVersion == version) planChanged(state.getBoolean("has"))
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                // A failed state read must not change the persisted policy.
            }
        }
    }

    private fun startPlanMonitor() {
        if (!visible || exiting || plansStopped || planMonitor?.isActive == true ||
            status !is CoreStatus.Ready || !enabled(BackgroundTask.Plans)) return
        val active = AtomicReference<String?>()
        planTurn = active
        planMonitor = scope.launch {
            val worker = coroutineContext.job
            while (!exiting && enabled(BackgroundTask.Plans)) {
                planWake.tryReceive()
                val version = planStateVersion
                var delayMs = 10_000L
                try {
                    val result = orcaCall(path, chatRequest("plan_tick"), planStarted = { id ->
                        // Publish before checking cancellation: either the callback
                        // rejects the turn, or stopPlanMonitor sees its registered ID.
                        active.set(id)
                        worker.isActive
                    })
                    val state = JSONObject(result)
                    if (!state.getBoolean("has") && planStateVersion == version) {
                        active.set(null)
                        planChanged(false)
                        break
                    }
                    delayMs = state.optLong("wait_seconds", 10L).coerceIn(1L, 60L) * 1_000L
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    // Retry on the next tick; the storage lease prevents duplicate execution.
                } finally {
                    active.set(null)
                }
                if (planStateVersion == version) {
                    withTimeoutOrNull(delayMs) { planWake.receive() }
                }
            }
        }
    }

    private fun stopPlanMonitor() {
        planMonitor?.cancel()
        planTurn?.get()?.let(::stopTurn)
        planTurn = null
        planMonitor = null
    }

    fun setEnabled(task: BackgroundTask, enable: Boolean) {
        notificationAllowed = app.canNotify()
        if (enable && !notificationAllowed) return
        if (task == BackgroundTask.Ball && enable) ballHidden = false
        policy = if (enable) policy or task.bit else policy and task.bit.inv()
        prefs.edit().putInt("background", policy).apply()
        syncService()
    }

    private fun syncService() {
        val chat = if (generating) BackgroundTask.Chat.bit else 0
        val channel = if (channelRunning || channelStarting) BackgroundTask.Channel.bit else 0
        val plans = if (planMonitor?.isActive == true) BackgroundTask.Plans.bit else 0
        val live = chat or channel or plans
        if (lastLive != live) {
            lastLive = live
            prefs.edit().putBoolean("unfinished", live != 0).apply()
        }
        if (live == 0) serviceFailed = false
        val ball = if (!ballHidden && android.provider.Settings.canDrawOverlays(app)) policy and BackgroundTask.Ball.bit else 0
        val desired = if (notificationAllowed && !serviceFailed) {
            (live and policy) or (policy and BackgroundTask.KeepAlive.bit) or ball
        } else 0
        // Never start a new foreground service after Android has hidden the activity.
        val next = if (visible) desired else desired and requested
        if (next == requested) return
        requested = next
        if (next == 0) {
            // A pending start must be handled by onStartCommand, which then stops itself.
            service?.let { running ->
                service = null
                running.stopSelf()
            }
        } else {
            try {
                service?.show(next) ?: app.startForegroundService(serviceIntent)
            } catch (_: RuntimeException) {
                service?.stopSelf()
                serviceUnavailable()
            }
        }
    }

    internal fun serviceTasks() = requested

    internal fun keepsRunningWithoutMainActivity() =
        requested and (BackgroundTask.KeepAlive.bit or BackgroundTask.Ball.bit or BackgroundTask.Plans.bit) != 0

    internal fun serviceUnavailable() {
        serviceFailed = true
        requested = 0
        notice = "系统未允许后台运行，离开应用时将停止任务。请检查通知权限与电池设置。"
        if (!visible) background()
    }

    // The activity can leave the channel page while an FFI call is in flight. Serialize any
    // following stop behind start, but never behind a model request or a delivery retry.
    suspend fun channel(request: JSONObject): JSONObject = scope.async {
        channelLock.withLock {
            val op = request.optString("op")
            val start = op == "channel_start"
            if (op == "channel_stop") {
                foregroundStatusJob?.cancel()
                foregroundStatusJob = null
                monitor?.cancel()
                monitor = null
            }
            if (start) {
                check(visible && !exiting && !channelStopping) { "请返回前台后再启动渠道。" }
                channelStarting = true
                syncService()
            }
            try {
                val result = JSONObject(orcaCall(path, request))
                channelSnapshot = result
                result
            } finally {
                if (start) channelStarting = false
                if (channelRunning && monitor?.isActive != true) monitorChannel()
                syncService()
            }
        }
    }.await()

    // A restore can replace channel configuration while the activity remains alive.
    // Refresh the in-memory status together with the SQLite-backed chat snapshot.
    internal fun dataChanged() {
        selectAgent(null)
        clearDesign()
        if (status is CoreStatus.Ready && visible) {
            refreshChannelStatus()
            refreshPlanState()
        }
    }

    private fun refreshChannelStatus() {
        foregroundStatusJob?.cancel()
        foregroundStatusJob = scope.launch {
            try {
                channel(chatRequest("channel_status"))
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                // The channel page has an explicit retry action; startup must remain usable
                // even when an old channel endpoint is unavailable.
            }
        }
    }

    private fun monitorChannel() {
        monitor = scope.launch {
            while (channelRunning) {
                delay(if (visible) 2500L else 12000L)
                if (!channelRunning) break
                try {
                    channel(chatRequest("channel_status"))
                    if (!channelRunning && !channelStopping) notice = "OneBot 已停止，请到消息渠道查看状态。"
                } catch (e: CancellationException) { throw e }
                catch (_: Exception) { notice = "暂时无法读取 OneBot 状态。" }
            }
        }
    }

    private fun stopChannel() {
        if (channelStopping || (!channelStarting && !channelRunning)) return
        channelStopping = true
        scope.launch {
            try { channel(chatRequest("channel_stop")) }
            catch (e: CancellationException) { throw e }
            catch (_: Exception) { notice = "未能确认渠道已停止，请到消息渠道检查。" }
            finally { channelStopping = false }
        }
    }

    private fun watchNetwork(active: Boolean) {
        val manager = app.getSystemService(ConnectivityManager::class.java) ?: return
        networkCallback?.let { runCatching { manager.unregisterNetworkCallback(it) } }
        networkCallback = null
        if (!active) return
        val callback = object : ConnectivityManager.NetworkCallback() {
            private var previous: Network? = null
            override fun onAvailable(network: Network) {
                if (previous != null && previous != network) changed()
                previous = network
            }
            override fun onLost(network: Network) { if (network == previous) changed() }
            private fun changed() {
                val source = this
                scope.launch {
                    if (networkCallback === source) notice = "网络连接变化可能中断本轮。应用不会自动重发，请先核对历史。"
                }
            }
        }
        try {
            manager.registerDefaultNetworkCallback(callback)
            networkCallback = callback
        } catch (_: RuntimeException) { /* Network hints are optional. */ }
    }
}
