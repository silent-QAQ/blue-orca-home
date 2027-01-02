package com.blueorca.home

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.AccessibilityServiceInfo
import android.app.*
import android.content.*
import android.os.Build
import android.os.PowerManager
import android.os.SystemClock
import android.view.KeyEvent
import android.view.accessibility.AccessibilityEvent
import android.widget.Toast
import androidx.compose.runtime.*
import kotlinx.coroutines.*
import org.json.JSONObject

internal class VolumeChord {
    private var plus: Long? = null
    private var minus: Long? = null
    private var fired = false

    fun key(up: Boolean, pressed: Boolean, time: Long): Boolean {
        if (up) plus = time.takeIf { pressed } else minus = time.takeIf { pressed }
        if (plus == null && minus == null) fired = false
        val a = plus ?: return false
        val b = minus ?: return false
        if (fired || kotlin.math.abs(a - b) > 350) return false
        fired = true
        return true
    }
}

class StopPhoneAssistant : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) { PhoneAssistantService.connected?.stopControl() }
}

class PhoneAssistantService : AccessibilityService() {
    companion object {
        internal var connected by mutableStateOf<PhoneAssistantService?>(null)
            private set
        private const val CHANNEL = "phone_control"
        private const val NOTIFICATION = 704
    }
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val manager get() = requireNotNull(getSystemService(NotificationManager::class.java))
    private var chord = VolumeChord()
    private var deadline = 0L
    private var job: Job? = null
    private var agent: ScreenAgent? = null
    internal var automatic by mutableStateOf(false)
        private set
    internal var controlling by mutableStateOf(false)
        private set
    internal var result by mutableStateOf("")
        private set
    private val screenOff = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) = stopControl()
    }
    override fun onServiceConnected() {
        super.onServiceConnected()
        if (connected !== this) {
            registerReceiver(screenOff, IntentFilter(Intent.ACTION_SCREEN_OFF))
            manager.cancel(NOTIFICATION)
            connected = this
        }
        updateKeys()
    }
    internal fun updateKeys() {
        chord = VolumeChord()
        val info = serviceInfo ?: return
        val flag = AccessibilityServiceInfo.FLAG_REQUEST_FILTER_KEY_EVENTS
        info.flags = if (livePrefs().getBoolean("volume_voice", false)) info.flags or flag else info.flags and flag.inv()
        serviceInfo = info
    }
    private fun unlocked() = getSystemService(PowerManager::class.java)?.isInteractive == true &&
        getSystemService(KeyguardManager::class.java)?.isKeyguardLocked == false

    override fun onKeyEvent(event: KeyEvent): Boolean {
        if (event.keyCode !in listOf(KeyEvent.KEYCODE_VOLUME_UP, KeyEvent.KEYCODE_VOLUME_DOWN) ||
            event.repeatCount != 0 || controlling || !livePrefs().getBoolean("volume_voice", false)) return false
        if (chord.key(event.keyCode == KeyEvent.KEYCODE_VOLUME_UP, event.action == KeyEvent.ACTION_DOWN, event.eventTime) && unlocked()) {
            val ball = (application as OrcaApplication).home.service?.voiceBall()
            if (BallVoiceService.running) BallVoiceService.stop()
            else if (ball != null) ball.toggleVoice(true)
            else startBallVoice(this, true)
        }
        // Pass through both edges of every key so single-key volume controls remain functional.
        return false
    }
    override fun onAccessibilityEvent(event: AccessibilityEvent?) = Unit
    override fun onInterrupt() = stopControl()
    override fun onUnbind(intent: Intent?): Boolean {
        disconnect()
        return super.onUnbind(intent)
    }
    override fun onDestroy() {
        disconnect()
        scope.cancel()
        super.onDestroy()
    }
    private fun disconnect() {
        if (connected === this) {
            stopControl()
            connected = null
            unregisterReceiver(screenOff)
        }
    }

    internal fun launchApp(component: ComponentName): Boolean {
        if (controlling) return false
        return launchValidated(component)
    }

    internal fun launchForTask(component: ComponentName): Boolean =
        automatic && authorized() && launchValidated(component)

    private fun launchValidated(component: ComponentName): Boolean {
        if (connected!==this || !unlocked() || component.packageName==packageName) return false
        return runCatching {
            val intent=Intent.makeMainActivity(component).addFlags(Intent.FLAG_ACTIVITY_RESET_TASK_IF_NEEDED)
            val launcher=Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER).setPackage(component.packageName)
            check(packageManager.queryIntentActivities(launcher,0).any { it.activityInfo.name==component.className })
            val info=packageManager.getActivityInfo(component,0)
            check(info.exported && info.enabled && info.applicationInfo.enabled)
            if (controlling) check(automatic && authorized())
            startActivity(intent)
        }.isSuccess
    }

    private fun allowed() = controlling && connected === this && unlocked() &&
        manager.areNotificationsEnabled() && (manager.getNotificationChannel(CHANNEL)?.importance ?: NotificationManager.IMPORTANCE_NONE) != NotificationManager.IMPORTANCE_NONE

    internal fun authorized() = allowed() && SystemClock.elapsedRealtime() < deadline &&
        manager.activeNotifications.any { it.id == NOTIFICATION }

    private var notification: Notification.Builder? = null

    internal fun reportProgress(message: String) {
        check(authorized()) { "接管授权已结束" }
        val builder = requireNotNull(notification)
        manager.notify(NOTIFICATION, builder.setContentText(message).build())
    }

    internal fun startControl(task: String, target: JSONObject, auto: Boolean = false) {
        if (Build.VERSION.SDK_INT < 30 || controlling || connected !== this || task.isBlank()) return
        try {
            manager.createNotificationChannel(NotificationChannel(CHANNEL, "手机接管", NotificationManager.IMPORTANCE_LOW))
            automatic = auto
            controlling = true
            deadline = SystemClock.elapsedRealtime() + PhoneControlLimits.SESSION_MS
            check(allowed()) { "请解锁并允许手机接管通知。" }
            val stop = PendingIntent.getBroadcast(this, 704, Intent(this, StopPhoneAssistant::class.java), PendingIntent.FLAG_IMMUTABLE)
            val builder = Notification.Builder(this, CHANNEL).setOnlyAlertOnce(true)
                .setContentTitle(if (auto) "大肥鱼之家 · 跨应用接管中" else "大肥鱼之家 · 手机接管中").setSmallIcon(R.drawable.orca)
                .setContentText(if (auto) "允许自动点击 · 点此停止接管" else "按需识别屏幕，确认后点击 · 点此停止接管")
                .setOngoing(true).setVisibility(Notification.VISIBILITY_PRIVATE)
                .setContentIntent(stop).setDeleteIntent(stop)
                .addAction(Notification.Action.Builder(null, "停止接管", stop).build())
            notification = builder
            manager.notify(NOTIFICATION, builder.build())
            result = ""
            val session = ScreenAgent(this, task, target, auto)
            agent = session
            session.show()
            job = scope.launch {
                while (SystemClock.elapsedRealtime() < deadline) {
                    delay(1000)
                    if (!allowed() || manager.activeNotifications.none { it.id == NOTIFICATION }) {
                        stopControl()
                        return@launch
                    }
                }
                stopControl("接管已满 5 分钟，已自动结束。")
            }
        } catch (e: Exception) { stopControl(if (e is IllegalStateException) e.message.orEmpty() else "无法开启接管，请检查无障碍与通知权限。") }
    }

    internal fun stopControl(message: String = "已停止接管") {
        if (!controlling) return
        controlling = false
        automatic = false
        deadline = 0L
        job?.cancel()
        job = null
        agent?.close()
        agent = null
        notification = null
        manager.cancel(NOTIFICATION)
        result = message
        Toast.makeText(this, message, Toast.LENGTH_SHORT).show()
    }
}
