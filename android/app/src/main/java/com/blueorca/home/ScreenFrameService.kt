package com.blueorca.home

import android.app.*
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.Bitmap
import android.graphics.PixelFormat
import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.media.ImageReader
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionManager
import android.os.*
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import java.io.ByteArrayOutputStream
import kotlin.math.roundToInt

// Only one pending system-approved frame. No projection ticket or pixels persisted on disk.
internal object ScreenFrame {
    var owner: String? = null
    var bytes by androidx.compose.runtime.mutableStateOf<ByteArray?>(null)
    var issue by androidx.compose.runtime.mutableStateOf("")
    fun clear() { owner = null; bytes = null; issue = "" }
}

class ScreenFrameService : Service() {
    private var projection: MediaProjection? = null
    private var reader: ImageReader? = null
    private var display: VirtualDisplay? = null
    private val main = Handler(Looper.getMainLooper())
    private var ticket: String? = null
    private var finished = false
    private val callback = object : MediaProjection.Callback() {
        override fun onStop() = finishFrame(null)
    }
    override fun onBind(intent: Intent?) = null
    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (ticket != null) return START_NOT_STICKY
        ticket = intent?.getStringExtra("ticket")
        try {
            val channel = "screenshot"
            requireNotNull(getSystemService(NotificationManager::class.java)).createNotificationChannel(
                NotificationChannel(channel, "单次截图", NotificationManager.IMPORTANCE_LOW))
            val notification = Notification.Builder(this, channel).setSmallIcon(R.drawable.orca)
                .setContentTitle("大肥鱼之家 · 正在截取一张图片").setOngoing(true).build()
            if (Build.VERSION.SDK_INT >= 29) startForeground(703, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION)
            else startForeground(703, notification)
            check(ticket != null && ticket == ScreenFrame.owner)
            @Suppress("DEPRECATION")
            val consent = requireNotNull(intent?.getParcelableExtra<Intent>("consent"))
            val session = requireNotNull(getSystemService(MediaProjectionManager::class.java)?.getMediaProjection(Activity.RESULT_OK, consent))
            projection = session
            session.registerCallback(callback, main)
            val metrics = resources.displayMetrics
            val scale = minOf(1f, 1600f / maxOf(metrics.widthPixels, metrics.heightPixels))
            val w = (metrics.widthPixels * scale).roundToInt().coerceAtLeast(1)
            val h = (metrics.heightPixels * scale).roundToInt().coerceAtLeast(1)
            val source = ImageReader.newInstance(w, h, PixelFormat.RGBA_8888, 2)
            reader = source
            source.setOnImageAvailableListener({ available ->
                if (finished || available !== reader) return@setOnImageAvailableListener
                try {
                    val image = available.acquireLatestImage() ?: return@setOnImageAvailableListener
                    val bitmap = image.use {
                        val plane = it.planes[0]
                        require(plane.pixelStride == 4)
                        val data = plane.buffer
                        val packed = java.nio.ByteBuffer.allocateDirect(w * h * 4)
                        repeat(h) { row ->
                            data.limit(data.capacity()); data.position(row * plane.rowStride); data.limit(data.position() + w * 4)
                            packed.put(data)
                        }
                        packed.rewind()
                        Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888).apply { copyPixelsFromBuffer(packed) }
                    }
                    stopCapture()
                    Thread {
                        val bytes = try {
                            val out = ByteArrayOutputStream()
                            check(bitmap.compress(Bitmap.CompressFormat.JPEG, 90, out))
                            out.toByteArray().takeIf { it.size <= 4194304 }
                        } catch (_: Exception) { null } finally { bitmap.recycle() }
                        main.post { finishFrame(bytes) }
                    }.start()
                } catch (_: Exception) { finishFrame(null) }
            }, main)
            display = requireNotNull(session.createVirtualDisplay("单次截图", w, h, metrics.densityDpi,
                DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR, source.surface, null, main))
            main.postDelayed({ finishFrame(null) }, 8000)
        } catch (_: Exception) { finishFrame(null) }
        return START_NOT_STICKY
    }
    private fun stopCapture() {
        display?.release(); display = null
        reader?.close(); reader = null
        projection?.unregisterCallback(callback)
        projection?.stop(); projection = null
    }
    private fun finishFrame(data: ByteArray?) {
        if (finished) return
        finished = true
        main.removeCallbacksAndMessages(null)
        stopCapture()
        if (ticket != null && ticket == ScreenFrame.owner) {
            if (data != null) ScreenFrame.bytes = data else ScreenFrame.issue = "未能截图，请重新授权或改用相册图片。"
        }
        stopSelf()
    }
    override fun onDestroy() {
        finishFrame(null)
        super.onDestroy()
    }
}
