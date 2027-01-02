package com.blueorca.home

import android.app.Application
import android.content.Context
import android.view.MotionEvent
import android.view.inputmethod.InputMethodManager
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import com.termux.terminal.TerminalSession
import com.termux.terminal.TerminalSessionClient
import com.termux.view.TerminalView
import com.termux.view.TerminalViewClient

internal enum class LinuxTab(val label: String) {
    Terminal("命令行"), DistroManager("发行版"), Termux("外部 Termux"), Bridge("工具桥接"), QQ("QQ"), SnowLuma("SnowLuma"), Other("其他应用")
}

/**
 * A seam for future Linux GUI apps. App launch is intentionally unavailable until a
 * Linux rootfs/bootstrap and a display backend are installed and validated.
 */
internal data class LinuxDisplaySpec(
    val width: Int = 1280,
    val height: Int = 720,
    val dpi: Int = 160
)

internal interface LinuxVirtualScreenEngine {
    val ready: Boolean
    fun start(spec: LinuxDisplaySpec): Result<Unit>
    fun stop(): Result<Unit>
}

internal data class LinuxApplicationDescriptor(
    val id: String,
    val title: String,
    val command: List<String>,
    val requiresDisplay: Boolean = true
)

internal interface LinuxAppBackend {
    val displayEngineReady: Boolean
    fun installedApplications(): List<LinuxApplicationDescriptor>
    fun launch(app: LinuxApplicationDescriptor): Result<Unit>
}

internal class LinuxWorkspace(app: Application) : AndroidViewModel(app) {
    val sessions = TerminalSessions(app)
    var tab by mutableStateOf(LinuxTab.Terminal)
    val snow = SnowLumaConsole()

    init {
        EmbeddedLinux.refresh(app)
        // Remove credentials written by earlier development builds.
        app.getSharedPreferences("snowluma_native_ui", Context.MODE_PRIVATE).edit().clear().apply()
    }

    override fun onCleared() {
        sessions.dispose()
    }
}

internal class TerminalSessions(private val context: Context) : TerminalSessionClient {
    private var nextNumber = 1
    val items = mutableStateListOf<TerminalSession>()
    var activeId by mutableStateOf<String?>(null)
    var attachedView: TerminalView? = null

    fun create() {
        val home = EmbeddedLinux.home(context).apply { mkdirs() }
        val env = EmbeddedLinux.env(context).toMutableMap()
        if (!EmbeddedLinux.ready(context)) env["PATH"] = "/system/bin:/system/xbin"
        val lines = when (Performance.current) {
            Budget.Small -> 500
            Budget.Medium -> 2000
            Budget.Full -> 5000
        }
        val session = TerminalSession(
            "/system/bin/sh", home.absolutePath, arrayOf("/system/bin/sh"),
            env.map { "${it.key}=${it.value}" }.toTypedArray(), lines, this
        )
        session.mSessionName = "终端 ${nextNumber++}"
        items += session
        activeId = session.mHandle
    }

    fun createDistro(id: String) {
        val dir = Distro.root(context,id)
        val cmd = Distro.command(context,dir,listOf("/bin/bash", "--login"))
        val session = TerminalSession(cmd.first(), context.filesDir.path, cmd.toTypedArray(),
            Distro.env(context).map { "${it.key}=${it.value}" }.toTypedArray(),
            if (Performance.current == Budget.Small) 500 else 2000, this)
        session.mSessionName = "${Distro.titles[id]} ${nextNumber++}"
        items += session
        select(session)
    }

    fun select(session: TerminalSession) {
        activeId = session.mHandle
    }

    fun close(session: TerminalSession) {
        // Termux creates the PTY only after the first layout; pid 0 is not a child.
        if (session.pid > 0) session.finishIfRunning()
        items.remove(session)
        if (activeId == session.mHandle) {
            val next = items.lastOrNull()
            activeId = next?.mHandle
        }
    }

    fun dispose() {
        items.filter { it.pid > 0 }.forEach(TerminalSession::finishIfRunning)
        items.clear()
        attachedView = null
    }

    override fun onTextChanged(changedSession: TerminalSession) {
        if (activeId == changedSession.mHandle) attachedView?.onScreenUpdated()
    }
    override fun onTitleChanged(changedSession: TerminalSession) = Unit
    override fun onSessionFinished(finishedSession: TerminalSession) = Unit
    override fun onCopyTextToClipboard(session: TerminalSession, text: String) = Unit
    override fun onPasteTextFromClipboard(session: TerminalSession?) = Unit
    override fun onBell(session: TerminalSession) = Unit
    override fun onColorsChanged(session: TerminalSession) { attachedView?.onScreenUpdated() }
    override fun onTerminalCursorStateChange(state: Boolean) = Unit
    override fun setTerminalShellPid(session: TerminalSession, pid: Int) = Unit
    override fun getTerminalCursorStyle(): Int? = null
    override fun logError(tag: String, message: String) = Unit
    override fun logWarn(tag: String, message: String) = Unit
    override fun logInfo(tag: String, message: String) = Unit
    override fun logDebug(tag: String, message: String) = Unit
    override fun logVerbose(tag: String, message: String) = Unit
    override fun logStackTraceWithMessage(tag: String, message: String, e: Exception) = Unit
    override fun logStackTrace(tag: String, e: Exception) = Unit
    override fun hasLogLevelDebug() = false
    override fun hasLogLevelVerbose() = false
}

@Composable
internal fun LinuxEnvironmentPage(workspace: LinuxWorkspace, visible: Boolean) {
    Column(Modifier.fillMaxSize().padding(horizontal = 16.dp, vertical = 8.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            SidebarButton()
            Text("Linux 运行环境", style = MaterialTheme.typography.headlineSmall)
        }
        Spacer(Modifier.height(8.dp))
        Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            LinuxTab.entries.forEach { item ->
                FilterChip(selected = workspace.tab == item, onClick = { workspace.tab = item }, label = { Text(item.label) })
            }
        }
        Spacer(Modifier.height(8.dp))
        when (workspace.tab) {
            LinuxTab.DistroManager -> DistroPane(workspace)
            LinuxTab.Terminal -> TerminalPane(workspace.sessions)
            LinuxTab.Termux -> TermuxPane()
            LinuxTab.Bridge -> TermuxBridgePane(visible)
            LinuxTab.QQ -> AppUnavailableCard(
                "QQ Linux 运行器尚未安装",
                "接入 Linux QQ 还需要 Linux rootfs、应用安装包和图形显示后端。虚拟屏幕引擎接口会在后续接入。"
            )
            LinuxTab.SnowLuma -> SnowLumaPane(workspace.snow, workspace.viewModelScope, visible)
            LinuxTab.Other -> AppUnavailableCard(
                "暂无已安装应用",
                "安装并验证 Linux 运行环境后，已接入的应用会显示在这里。"
            )
        }
    }
}

@Composable
private fun TerminalPane(sessions: TerminalSessions) {
    val app = LocalContext.current.applicationContext
    val busy by EmbeddedLinux.busy.collectAsState()
    val status by EmbeddedLinux.status.collectAsState()
    val installed = EmbeddedLinux.ready(app)
    Column(Modifier.fillMaxSize()) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Row(Modifier.weight(1f).horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                sessions.items.forEach { session ->
                    val active = session.mHandle == sessions.activeId
                    AssistChip(
                        onClick = { sessions.select(session) },
                        label = { Text(session.mSessionName ?: "终端", maxLines = 1) },
                        leadingIcon = { if (active) Text("●") }
                    )
                }
            }
            TextButton(onClick = sessions::create) { Text("+ 新建") }
        }
        if (sessions.items.isEmpty()) {
            Box(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.Center) {
                Column(horizontalAlignment = Alignment.CenterHorizontally) {
                    Button(onClick = sessions::create) { Text(if (installed) "打开内置终端" else "打开基础 Shell") }
                    if (!installed) Text("初始化后可用 Python 3.11 和 Git 常用命令，无需安装 Termux。", Modifier.padding(12.dp))
                }
            }
        } else {
            key(sessions.activeId) {
                val active = sessions.items.firstOrNull { it.mHandle == sessions.activeId }
                if (active != null) {
                    TerminalSurface(
                        active, sessions,
                        Modifier.weight(1f).fillMaxWidth().padding(vertical = 4.dp)
                    )
                }
            }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                TextButton(onClick = {
                    val active = sessions.items.firstOrNull { it.mHandle == sessions.activeId }
                    if (active != null) sessions.close(active)
                }) { Text("关闭会话") }
                TextButton(onClick = {
                    sessions.attachedView?.requestFocus()
                    val keyboard = sessions.attachedView?.context
                        ?.getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager
                    sessions.attachedView?.let { keyboard?.showSoftInput(it, InputMethodManager.SHOW_IMPLICIT) }
                }) { Text("键盘") }
            }
        }
        if (sessions.items.isNotEmpty()) Row(Modifier.horizontalScroll(rememberScrollState())) {
            for ((label, code) in listOf("Esc" to "\u001b", "Tab" to "\t", "Ctrl+C" to "\u0003", "↑" to "\u001b[A", "↓" to "\u001b[B", "←" to "\u001b[D", "→" to "\u001b[C")) {
                TextButton(onClick = { sessions.items.find { it.mHandle == sessions.activeId }?.write(code) }) { Text(label) }
            }
        }
        if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        if (status.isNotBlank()) Text(status, maxLines = 3, style = MaterialTheme.typography.bodySmall)
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(if (installed) "内置 Python · Git 子集（Dulwich）" else "Maven Central + GitHub · 约 3.7 MiB",
                Modifier.weight(1f), style = MaterialTheme.typography.bodySmall)
            if (busy) TextButton(onClick = EmbeddedLinux::cancel) { Text("取消") }
            else if (!installed) Button(onClick = { EmbeddedLinux.install(app) }) { Text("初始化内置环境") }
        }
    }
}

@Composable
private fun TerminalSurface(session: TerminalSession, sessions: TerminalSessions, modifier: Modifier) {
    val context = LocalContext.current
    val fontSize = with(LocalDensity.current) { 14.sp.roundToPx() }
    AndroidView(
        modifier = modifier,
        factory = { viewContext ->
            TerminalView(viewContext, null).apply {
                setTextSize(fontSize)
                isFocusableInTouchMode = true
                setTerminalViewClient(object : TerminalViewClient {
                    override fun onScale(scale: Float) = scale
                    override fun onSingleTapUp(e: MotionEvent) {
                        requestFocus()
                        val keyboard = context.getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager
                        keyboard?.showSoftInput(this@apply, InputMethodManager.SHOW_IMPLICIT)
                    }
                    override fun shouldBackButtonBeMappedToEscape() = false
                    override fun shouldEnforceCharBasedInput() = false
                    override fun shouldUseCtrlSpaceWorkaround() = false
                    override fun isTerminalViewSelected() = true
                    override fun copyModeChanged(copyMode: Boolean) = Unit
                    override fun onKeyDown(keyCode: Int, e: android.view.KeyEvent, session: TerminalSession) = false
                    override fun onKeyUp(keyCode: Int, e: android.view.KeyEvent) = false
                    override fun onLongPress(event: MotionEvent) = false
                    override fun readControlKey() = false
                    override fun readAltKey() = false
                    override fun readShiftKey() = false
                    override fun readFnKey() = false
                    override fun onCodePoint(codePoint: Int, ctrlDown: Boolean, session: TerminalSession) = false
                    override fun onEmulatorSet() = Unit
                    override fun logError(tag: String, message: String) = Unit
                    override fun logInfo(tag: String, message: String) = Unit
                    override fun logWarn(tag: String, message: String) = Unit
                    override fun logDebug(tag: String, message: String) = Unit
                    override fun logVerbose(tag: String, message: String) = Unit
                    override fun logStackTraceWithMessage(tag: String, message: String, e: Exception) = Unit
                    override fun logStackTrace(tag: String, e: Exception) = Unit
                })
                sessions.attachedView = this
                attachSession(session)
            }
        },
        update = { view ->
            sessions.attachedView = view
            if (view.currentSession !== session) view.attachSession(session)
        },
        onRelease = { if (sessions.attachedView === it) sessions.attachedView = null }
    )
}

@Composable
private fun AppUnavailableCard(title: String, detail: String) {
    Surface(Modifier.fillMaxWidth(), color = Color.White, shape = RoundedCornerShape(18.dp)) {
        Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text(title, style = MaterialTheme.typography.titleMedium)
            Text(detail, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}
