package com.blueorca.home

import android.animation.ValueAnimator
import android.content.Context
import android.content.res.AssetManager
import android.graphics.BitmapFactory
import android.graphics.SurfaceTexture
import android.view.Surface
import android.opengl.EGL14.*
import android.opengl.EGLConfig
import android.opengl.GLES20
import android.opengl.GLUtils
import android.os.Handler
import android.os.HandlerThread
import android.os.SystemClock
import android.util.Log
import android.view.TextureView
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.*
import androidx.compose.runtime.DisposableEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.viewinterop.AndroidView
import org.json.JSONObject
import kotlin.math.abs
import kotlin.math.sin

private const val ROOT = "live2d/dafeiyu"
internal fun availableFishActions(assets: AssetManager) = IdleMotion(assets).actions

@Composable
internal fun FishBackground(modifier: Modifier, dimmed: Boolean) {
    val context = androidx.compose.ui.platform.LocalContext.current
    val prefs = remember(context) { context.getSharedPreferences("live2d", Context.MODE_PRIVATE) }
    var liveEnabled by remember(prefs) { mutableStateOf(prefs.getBoolean("enabled", true)) }
    DisposableEffect(prefs) {
        val listener = android.content.SharedPreferences.OnSharedPreferenceChangeListener { _, key ->
            if (key == "enabled") liveEnabled = prefs.getBoolean("enabled", true)
        }
        prefs.registerOnSharedPreferenceChangeListener(listener)
        onDispose { prefs.unregisterOnSharedPreferenceChangeListener(listener) }
    }
    var fallback by remember { mutableStateOf(false) }
    Box(modifier.alpha(if (dimmed) 0.62f else 1f), contentAlignment = Alignment.Center) {
        if (fallback || !liveEnabled) Image(painterResource(R.drawable.dafeiyu), null, Modifier.fillMaxSize(0.7f))
        else AndroidView(factory = { FishView(it) { fallback = true } }, modifier = Modifier.fillMaxSize())
    }
}

// A TextureView participates in Compose clipping and z-order. It owns no touch handlers.
private class FishView(context: Context, private val failed: () -> Unit) :
    TextureView(context), TextureView.SurfaceTextureListener {
    private lateinit var worker: Handler
    private lateinit var renderer: FishRenderer

    init {
        isOpaque = false
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
        surfaceTextureListener = this
    }

    override fun onSurfaceTextureAvailable(surface: SurfaceTexture, w: Int, h: Int) {
        val thread = HandlerThread("Dafeiyu-GL").apply { start() }
        worker = Handler(thread.looper)
        renderer = FishRenderer(context.assets, worker) {
            post { if (surfaceTexture === surface) failed() }
        }
        val current = renderer
        worker.post { current.start(surface, w, h, context.getSharedPreferences("live2d", Context.MODE_PRIVATE)) }
    }

    override fun onSurfaceTextureSizeChanged(surface: SurfaceTexture, w: Int, h: Int) {
        val current = renderer
        worker.post { current.resize(w, h) }
    }

    override fun onSurfaceTextureDestroyed(surface: SurfaceTexture): Boolean {
        // Finish any in-flight upload/draw before releasing the SurfaceTexture, off the UI thread.
        val current = renderer
        worker.removeCallbacksAndMessages(null)
        worker.post { current.close(); surface.release() }
        worker.looper.quitSafely()
        return false
    }

    override fun onSurfaceTextureUpdated(surface: SurfaceTexture) = Unit
}

// The supplied idle.motion3 contains only linear segments (kind, end time, end value).
internal class IdleMotion(assets: AssetManager) {
    private val json = JSONObject(assets.open("$ROOT/idle.motion3.json").bufferedReader().use { it.readText() })
    private val duration = json.getJSONObject("Meta").getDouble("Duration")
    private val curves = json.getJSONArray("Curves")
    private val tracks = List(curves.length()) { index ->
        val points = curves.getJSONObject(index).getJSONArray("Segments")
        FloatArray(points.length()) { points.getDouble(it).toFloat() }.also { track ->
            require((2 until track.size step 3).all { track[it] == 0f })
        }
    }
    // Dafeiyu's AngleX/Y/Z are physics inputs with no mesh keys of their own.
    // Drive the deformation outputs from physics settings 1–3 directly for idle.
    private val inputs = List(curves.length()) { curves.getJSONObject(it).getString("Id") }
    val ids = inputs.map {
        when (it) {
            "ParamAngleX", "ParamAngleY", "ParamAngleZ" -> "${it}2"
            "ParamBreath" -> "ParamBodyAngleY"
            else -> it
        }
    }.toTypedArray() + arrayOf("ParamEyeLOpen", "ParamEyeROpen", "Param80", "Param81", "Param82", "Param83")
    val actions = buildList {
        if ("ParamEyeLOpen" in ids && "ParamEyeROpen" in ids) add("blink")
        if ("ParamAngleX2" in ids) { add("look_left"); add("look_right"); add("shake_head") }
        if ("ParamAngleY2" in ids) add("nod")
    }
    private val values = FloatArray(ids.size)
    private var action = ""
    private var actionStart = 0.0

    fun setAction(name: String) {
        if (name in actions) {
            action = name
            actionStart = SystemClock.uptimeMillis() / 1000.0
        }
    }

    fun sample(seconds: Double): FloatArray {
        val t = (seconds % duration).toFloat()
        tracks.forEachIndexed { i, track ->
            var end = 3
            while (end + 3 < track.size && t > track[end]) end += 3
            val fraction = (t - track[end - 3]) / (track[end] - track[end - 3])
            values[i] = track[end - 2] + fraction * (track[end + 1] - track[end - 2])
            if (inputs[i] == "ParamBreath") values[i] *= 10f
        }
        val eye = (abs(seconds % 4.6 - 3.2) / 0.13).coerceAtMost(1.0).toFloat()
        values[tracks.size] = eye
        values[tracks.size + 1] = eye
        // A short phase lag from the base to the tip of the tail.
        repeat(4) { i -> values[tracks.size + 2 + i] = .16f * sin(seconds * 1.6 - i * .45).toFloat() }
        val elapsed = seconds - actionStart
        val phase = (elapsed / .55).coerceIn(0.0, 1.0)
        when (action) {
            "blink" -> {
                val close = if (phase < .5) phase * 2 else (1 - phase) * 2
                values[tracks.size] = close.toFloat()
                values[tracks.size + 1] = close.toFloat()
            }
            "look_left", "look_right", "nod", "shake_head" -> {
                val key = if (action == "nod") "ParamAngleY2" else "ParamAngleX2"
                val index = ids.indexOf(key)
                if (index >= 0) {
                    val direction = if (action == "look_left" || action == "shake_head") -1f else 1f
                    val magnitude = if (action == "nod") 10f else 16f
                    values[index] = (sin(phase * Math.PI * 2) * (1 - phase) * magnitude * direction).toFloat()
                }
            }
        }
        if (phase >= 1.0) action = ""
        return values
    }
}

internal class FishRenderer(
    private val assets: AssetManager, private val worker: Handler, private val failed: () -> Unit
) : Runnable {
    private var display = EGL_NO_DISPLAY
    private var surface = EGL_NO_SURFACE
    private var context = EGL_NO_CONTEXT
    private var handle = 0L
    private var width = 0
    private var height = 0
    private var startTime = 0L
    private lateinit var motion: IdleMotion
    private lateinit var prefs: android.content.SharedPreferences
    private var lastActionNonce = 0L
    private var visible = true

    private external fun create(data: ByteArray, ids: Array<String>): Long
    private external fun bindTexture(handle: Long, index: Int)
    private external fun draw(handle: Long, w: Int, h: Int, values: FloatArray): Boolean
    private external fun release(handle: Long)

    fun start(target: Any, w: Int, h: Int, prefs: android.content.SharedPreferences) {
        try {
            this.prefs = prefs
            System.loadLibrary("orca_live2d")
            display = eglGetDisplay(EGL_DEFAULT_DISPLAY)
            check(eglInitialize(display, null, 0, null, 0))
            val attributes = intArrayOf(EGL_RENDERABLE_TYPE, EGL_OPENGL_ES2_BIT, EGL_SURFACE_TYPE, EGL_WINDOW_BIT,
                EGL_RED_SIZE, 8, EGL_GREEN_SIZE, 8, EGL_BLUE_SIZE, 8, EGL_ALPHA_SIZE, 8, EGL_STENCIL_SIZE, 8, EGL_NONE)
            val configs = arrayOfNulls<EGLConfig>(1)
            check(eglChooseConfig(display, attributes, 0, configs, 0, 1, IntArray(1), 0) && configs[0] != null)
            context = eglCreateContext(display, configs[0], EGL_NO_CONTEXT, intArrayOf(EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE), 0)
            check(context != EGL_NO_CONTEXT)
            surface = eglCreateWindowSurface(display, configs[0], target, intArrayOf(EGL_NONE), 0)
            check(surface != EGL_NO_SURFACE && eglMakeCurrent(display, surface, surface, context))
            motion = IdleMotion(assets)
            handle = create(assets.open("$ROOT/dafeiyu.moc3").use { it.readBytes() }, motion.ids)
            check(handle != 0L) { "模型初始化失败" }
            repeat(3) { i ->
                val bitmap = assets.open("$ROOT/texture_0$i.png").use { requireNotNull(BitmapFactory.decodeStream(it)) }
                try {
                    bindTexture(handle, i)
                    GLUtils.texImage2D(GLES20.GL_TEXTURE_2D, 0, bitmap, 0)
                    check(GLES20.glGetError() == GLES20.GL_NO_ERROR) { "纹理加载失败" }
                } finally { bitmap.recycle() }
            }
            prefs.getString("background_path", null)?.let { path ->
                decodeBackground(path)?.let { bitmap ->
                    try {
                        bindTexture(handle, 3)
                        GLUtils.texImage2D(GLES20.GL_TEXTURE_2D, 0, bitmap, 0)
                        check(GLES20.glGetError() == GLES20.GL_NO_ERROR) { "背景加载失败" }
                    } finally { bitmap.recycle() }
                }
            }
            startTime = SystemClock.uptimeMillis()
            resize(w, h)
        } catch (e: LinkageError) { fallback(e) }
          catch (e: Exception) { fallback(e) }
          catch (e: OutOfMemoryError) { fallback(e) }
    }

    fun resize(w: Int, h: Int) {
        width = w
        height = h
        worker.removeCallbacks(this)
        if (visible && handle != 0L && w > 0 && h > 0) worker.post(this)
    }

    fun setVisible(value: Boolean) {
        visible = value
        worker.removeCallbacks(this)
        if (visible && handle != 0L && width > 0 && height > 0) worker.post(this)
    }

    override fun run() {
        if (!visible || handle == 0L) return
        val now = SystemClock.uptimeMillis()
        val action = prefs.getString("active_action", "").orEmpty()
        val nonce = prefs.getLong("action_nonce", 0L)
        if (nonce != lastActionNonce) {
            lastActionNonce = nonce
            motion.setAction(action)
        }
        val values = motion.sample(now / 1000.0)
        if (!draw(handle, width, height, values) || !eglSwapBuffers(display, surface)) {
            fallback(IllegalStateException("模型绘制失败"))
        } else if (ValueAnimator.areAnimatorsEnabled()) worker.postAtTime(this, now + 50L)
    }

    private fun fallback(error: Throwable) {
        Log.w("Dafeiyu", "使用静态头像", error)
        close()
        failed()
    }

    fun close() {
        if (display == EGL_NO_DISPLAY) return
        if (handle != 0L) release(handle)
        handle = 0L
        eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT)
        if (surface != EGL_NO_SURFACE) eglDestroySurface(display, surface)
        if (context != EGL_NO_CONTEXT) eglDestroyContext(display, context)
        eglTerminate(display)
        eglReleaseThread()
        display = EGL_NO_DISPLAY
    }

    private fun decodeBackground(path: String): android.graphics.Bitmap? {
        val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeFile(path, options)
        if (options.outWidth <= 0 || options.outHeight <= 0) return null
        options.inJustDecodeBounds = false
        options.inSampleSize = 1
        while (options.outWidth / options.inSampleSize > 2048 || options.outHeight / options.inSampleSize > 2048) {
            options.inSampleSize *= 2
        }
        return BitmapFactory.decodeFile(path, options)
    }
}
