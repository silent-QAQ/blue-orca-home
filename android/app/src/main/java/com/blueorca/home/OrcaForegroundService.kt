package com.blueorca.home

import android.Manifest
import android.app.*
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder

private const val channelId = "active_tasks"
private const val notificationId = 702
private const val stopAction = "com.blueorca.home.STOP_TASKS"

internal fun Context.canNotify(): Boolean {
    if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) return false
    val manager = getSystemService(NotificationManager::class.java) ?: return false
    return manager.areNotificationsEnabled() && manager.getNotificationChannel(channelId)?.importance != NotificationManager.IMPORTANCE_NONE
}

class OrcaForegroundService : Service() {
    private var ball: FloatingBall? = null
    internal fun voiceBall() = ball?.takeIf { it.isShown() }
    internal fun suspendBall(hidden: Boolean) { ball?.suspendDisplay(hidden) }
    private val home get() = (application as OrcaApplication).home
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val tasks = home.serviceTasks()
        if (tasks == 0) {
            stopSelf(startId)
        } else {
            home.service = this
            try {
                show(tasks)
                if (intent?.action == stopAction) home.stopAll()
            } catch (_: RuntimeException) {
                home.serviceUnavailable()
                stopSelf(startId)
            }
        }
        return START_NOT_STICKY
    }

    internal fun show(tasks: Int) {
        check(canNotify())
        val manager = requireNotNull(getSystemService(NotificationManager::class.java))
        manager.createNotificationChannel(NotificationChannel(channelId, "后台任务", NotificationManager.IMPORTANCE_LOW))
        val open = PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        val stop = PendingIntent.getService(this, 1, Intent(this, OrcaForegroundService::class.java).setAction(stopAction), PendingIntent.FLAG_IMMUTABLE)
        val chat = tasks and BackgroundTask.Chat.bit != 0
        val channel = tasks and BackgroundTask.Channel.bit != 0
        val plans = tasks and BackgroundTask.Plans.bit != 0
        val showBall = tasks and BackgroundTask.Ball.bit != 0
        val notification = Notification.Builder(this, channelId)
            .setSmallIcon(R.drawable.orca)
            .setContentTitle(getString(R.string.app_name))
            .setContentText(when {
                plans && channel -> "OneBot 渠道运行中 · 长期计划运行中"
                plans -> "长期计划运行中"
                chat && channel -> "正在生成回复，OneBot 渠道运行中"
                chat -> "正在生成回复，工具审批请返回应用"
                channel -> "OneBot 渠道运行中"
                showBall -> "悬浮球已开启 · 长按语音对话"
                else -> "后台保活已开启，系统仍可能停止应用"
            })
            .setVisibility(Notification.VISIBILITY_PRIVATE)
            .setContentIntent(open).setOnlyAlertOnce(true).setOngoing(true)
            .addAction(Notification.Action.Builder(null, "停止全部任务", stop).build())
            .build()
        if (Build.VERSION.SDK_INT >= 29) {
            var type = if (chat) ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC else 0
            if ((channel || plans || showBall || tasks and BackgroundTask.KeepAlive.bit != 0) && Build.VERSION.SDK_INT >= 34) {
                type = type or ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE
            }
            if (type != 0) startForeground(notificationId, notification, type)
            else startForeground(notificationId, notification)
        } else startForeground(notificationId, notification)
        if (showBall && ball == null) {
            try { ball = FloatingBall(this, home).also { it.show() } }
            catch (_: RuntimeException) {
                home.notice = "无法显示悬浮球，请检查悬浮窗权限。"
                home.hideBall()
            }
        } else if (!showBall) {
            ball?.close()
            ball = null
        }
    }

    override fun onConfigurationChanged(newConfig: android.content.res.Configuration) {
        super.onConfigurationChanged(newConfig)
        ball?.collapse()
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        if (!home.keepsRunningWithoutMainActivity() && rootIntent?.component?.className != QuickChatActivity::class.java.name) home.exit()
        super.onTaskRemoved(rootIntent)
    }

    override fun onTimeout(startId: Int, fgsType: Int) {
        home.notice = "系统后台运行时限已到，已请求停止任务。"
        home.stopAll()
        stopSelf()
    }

    override fun onDestroy() {
        ball?.close()
        ball = null
        if (home.service === this) {
            home.service = null
            if (home.serviceTasks() != 0) home.serviceUnavailable()
        }
        super.onDestroy()
    }
}
