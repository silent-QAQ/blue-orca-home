package com.blueorca.home

import android.Manifest
import android.app.KeyguardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Bundle
import android.provider.Settings
import android.view.WindowManager
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.*

internal fun startBallVoice(context: Context, free: Boolean, pressId: Long? = null) {
    if (BallVoiceService.running) { BallVoiceService.stop(); return }
    if (context.getSystemService(KeyguardManager::class.java)?.isKeyguardLocked != false) return
    if (!Settings.canDrawOverlays(context) || !context.canNotify()) {
        Toast.makeText(context, "请先在设置中允许悬浮窗和通知。", Toast.LENGTH_SHORT).show()
        return
    }
    try {
        context.startActivity(Intent(context, VoiceStartActivity::class.java)
            .putExtra("free", free).putExtra("press", pressId ?: 0L)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_NO_ANIMATION))
    } catch (_: RuntimeException) {
        Toast.makeText(context, "请允许后台启动语音，或回到应用再试。", Toast.LENGTH_SHORT).show()
    }
}

// Android requires a visible activity when granting while-in-use microphone
// access. Hand off immediately after the microphone service enters foreground.
class VoiceStartActivity : ComponentActivity() {
    private var requested = false
    private var starting = false
    private val microphone = registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (!granted) fail("请允许使用麦克风后再试。")
        else if (lifecycle.currentState.isAtLeast(androidx.lifecycle.Lifecycle.State.RESUMED)) startWhenReady()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE or WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE)
        window.setWindowAnimations(0)
        if (savedInstanceState != null) finish()
    }

    override fun onResume() {
        super.onResume()
        startWhenReady()
    }

    private fun startWhenReady() {
        if (starting || isFinishing) return
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            if (!requested) {
                requested = true
                microphone.launch(Manifest.permission.RECORD_AUDIO)
            }
            return
        }
        val free = intent.getBooleanExtra("free", false)
        val pressId = intent.getLongExtra("press", 0L)
        if (!free && (application as OrcaApplication).home.service?.voiceBall()?.pendingPress(pressId) == null) {
            if (requested) fail("已授权，请重新按住说话。") else finish()
            return
        }
        starting = true
        lifecycleScope.launch {
            try {
                val ready = CompletableDeferred<Unit>()
                if (!BallVoiceService.running && BallVoiceService.launching == null) {
                    BallVoiceService.launching = ready
                    try {
                        startForegroundService(Intent(this@VoiceStartActivity, BallVoiceService::class.java)
                            .putExtra("free", free).putExtra("press", pressId))
                        if (withTimeoutOrNull(5000) { ready.await() } == null) fail("语音启动超时，请重试。")
                    } finally {
                        if (BallVoiceService.launching === ready) BallVoiceService.launching = null
                    }
                }
            } catch (e: CancellationException) { throw e }
            catch (_: Exception) { fail("系统未允许启动录音，请回到应用再试。") }
            finally { finish() }
        }
    }

    private fun fail(message: String) {
        Toast.makeText(this, message, Toast.LENGTH_SHORT).show()
        finish()
    }
}
