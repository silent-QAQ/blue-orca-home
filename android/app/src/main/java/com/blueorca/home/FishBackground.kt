package com.blueorca.home

import android.animation.ValueAnimator
import android.content.Context
import android.content.res.AssetManager
import android.graphics.BitmapFactory
import android.graphics.SurfaceTexture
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
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.viewinterop.AndroidView
import org.json.JSONObject
import kotlin.math.abs
import kotlin.math.sin

private const val ROOT = "live2d/dafeiyu"

@Composable
internal fun FishBackground(modifier: Modifier, dimmed: Boolean, preview: Boolean = false) {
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
    // With history, the parent of the scrollable message list observes unconsumed taps.
    val touch = if (!dimmed && !fallback && (liveEnabled || preview)) Modifier.fishTouch(prefs) else Modifier
    Box(modifier.then(touch).alpha(if (dimmed) 0.62f else 1f), contentAlignment = Alignment.Center) {
        if (fallback || (!liveEnabled && !preview)) Image(painterResource(R.drawable.dafeiyu), null, Modifier.fillMaxSize(0.7f))
        else AndroidView(factory = { FishView(it) { fallback = true } }, modifier = Modifier.fillMaxSize())
    }
}

// A TextureView participates in Compose clipping and z-order. It owns no touch handlers.
internal class FishView(context: Context, private val floating: Boolean = false, private val failed: () -> Unit) :
    TextureView(context), TextureView.SurfaceTextureListener {
    private lateinit var worker: Handler
    private lateinit var renderer: FishRenderer

    init {
        isOpaque = false
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
        surfaceTextureListener = this
    }

    override fun onWindowVisibilityChanged(visibility: Int) {
        super.onWindowVisibilityChanged(visibility)
        if (!floating && visibility==VISIBLE && isAttachedToWindow) {
            FishReactions.attach(context,this)
            FishReactions.refresh()
        } else FishReactions.detach(this)
    }
    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        if (!floating && windowVisibility==VISIBLE) FishReactions.attach(context,this)
    }
    override fun onDetachedFromWindow() {
        FishReactions.detach(this)
        super.onDetachedFromWindow()
    }
    override fun onSurfaceTextureAvailable(surface: SurfaceTexture, w: Int, h: Int) {
        val thread = HandlerThread("Dafeiyu-GL").apply { start() }
        worker = Handler(thread.looper)
        renderer = FishRenderer(context, worker, floating=floating) {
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
internal class IdleMotion(assets: AssetManager) : AvatarMotion {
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
    override val lips = listOf("ParamMouthOpenY")
    override val ids = inputs.map {
        when (it) {
            "ParamAngleX", "ParamAngleY", "ParamAngleZ" -> "${it}2"
            "ParamBreath" -> "ParamBodyAngleY"
            else -> it
        }
    }.toTypedArray() + extras.toTypedArray()
    private val values = FloatArray(ids.size)
    private var action: FishAction? = null
    private var actionStart = 0.0

    override fun setAction(next: FishAction?, seconds: Double) {
        action = next
        actionStart = seconds
    }

    override fun sample(seconds: Double, gyro: FishGyro): FloatArray {
        values.fill(0f)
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
        // Counter-rotate the torso and delay the hair, hem and tail tips.
        val turn = sin(seconds*.93).toFloat()
        val roll = sin(seconds*1.13+.4).toFloat()
        fun put(id: String, value: Float) { values[ids.indexOf(id)] = value }
        put("ParamBodyAngleX", 6*turn + gyro.x*.42f)
        put("ParamBodyAngleXX", 4*turn + gyro.x*.25f)
        put("ParamBodyAngleY3", 4*roll + gyro.y*.36f)
        put("ParamBodyAngleZ", -4*roll - gyro.x*.18f)
        put("ParamBodyAngleZ2", 5*turn)
        put("@leftArm", .05f+.065f*roll); put("@rightArm", .05f-.065f*roll)
        put("@stride", .02f*turn); put("@lift", .006f*roll)
        put("Param", 2*turn); put("Param2", 2*roll); put("Param3", 1.6f*turn)
        put("Param4", 2*roll); put("Param5", -2*roll)
        put("Param49", 2.5f*roll); put("Param62", -2.5f*roll)
        repeat(4) { j ->
            put("Param${76+j}", 2.1f*sin(seconds*1.13-j*.4).toFloat())
            put("Param${84+j}", 2.3f*sin(seconds*1.32-j*.36).toFloat())
        }
        // A short phase lag from the base to the tip of the tail.
        repeat(4) { i -> values[tracks.size + 2 + i] = .31f * sin(seconds * 1.6 - i * .45).toFloat() }
        values[ids.indexOf("ParamAngleX2")] += gyro.x
        values[ids.indexOf("ParamAngleY2")] += gyro.y
        values[ids.indexOf("ParamEyeBallX")] = gyro.x / 24
        values[ids.indexOf("ParamEyeBallY")] = gyro.y / 20
        action?.let {
            val phase = (seconds - actionStart) * 1000 / it.duration
            if (phase >= 1) action = null else it.applyTo(ids, values, phase)
        }
        return values
    }
}

internal class FishRenderer(
    private val app: Context, private val worker: Handler, private val wallpaper: Boolean = false, private val floating: Boolean = false, private val failed: () -> Unit
) : Runnable {
    private val assets = app.assets
    private val gyro = FishGyro(app.getSystemService(android.hardware.SensorManager::class.java), worker)
    private val layer = SceneLayer(worker) { backgroundError() }
    private var revision = Long.MIN_VALUE
    private var display = EGL_NO_DISPLAY
    private var surface = EGL_NO_SURFACE
    private var context = EGL_NO_CONTEXT
    private var handle = 0L
    private var width = 0
    private var height = 0

    private lateinit var motion: AvatarMotion
    private val bubble = BubbleOverlay(app,worker,wallpaper)
    private var modelId = ""
    private var outfit: String? = null
    private var bowl = false
    private var lips = intArrayOf()
    private lateinit var prefs: android.content.SharedPreferences
    private var lastReaction = -1L
    private var lastActionNonce = 0L
    private var visible = true

    private external fun create(data: ByteArray, ids: Array<String>, textures: Int, builtin: Boolean): Long
    private external fun dress(handle: Long, keys: Array<String>, dyes: IntArray)
    private external fun bindTexture(handle: Long, index: Int)
    private external fun clearPatches(handle: Long)
    private var patches = emptyList<String>()
    private external fun draw(handle: Long, w: Int, h: Int, values: FloatArray, top: Int): Boolean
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
            loadAvatar()
            lastActionNonce = prefs.getLong("action_nonce", 0L)
            resize(w, h)
        } catch (e: LinkageError) { fallback(e) }
          catch (e: Exception) { fallback(e) }
          catch (e: OutOfMemoryError) { fallback(e) }
    }

    private fun loadAvatar() {
        val id = prefs.avatarId()
        try { loadModel(id) }
        catch (e: Throwable) {
            if (id == DEFAULT_AVATAR || (e !is Exception && e !is OutOfMemoryError)) throw e
            if (prefs.avatarId() == id) prefs.edit().remove("avatar").putString("avatar_failed",id).apply()
            loadModel(DEFAULT_AVATAR)
        }
    }

    private var textureLimit = 0
    private fun textureBudget() = if (floating) 512 else Performance.current.texture

    private fun builtinTexture(path: String): android.graphics.Bitmap {
        val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        assets.open(path).use { BitmapFactory.decodeStream(it, null, options) }
        options.inJustDecodeBounds = false
        options.inSampleSize = 1
        while (maxOf(options.outWidth, options.outHeight) / options.inSampleSize > textureLimit)
            options.inSampleSize *= 2
        return assets.open(path).use { requireNotNull(BitmapFactory.decodeStream(it, null, options)) }
    }

    private fun loadModel(id: String) {
            textureLimit = textureBudget()
            if (handle != 0L) release(handle)
            handle = 0L
            val dir = if (id == DEFAULT_AVATAR) null else app.avatarDir(id)
            val meta = dir?.let { JSONObject(it.resolve("model.json").readText()) }
            motion = if (dir == null) IdleMotion(assets) else ImportedMotion(dir,requireNotNull(meta))
            val count = meta?.getInt("textures") ?: 3
            val data = dir?.resolve("model.moc3")?.readBytes() ?: assets.open("$ROOT/dafeiyu.moc3").use { it.readBytes() }
            handle = create(data, motion.ids, count, dir == null)
            check(handle != 0L) { "模型初始化失败" }
            repeat(count) { i ->
                val bitmap = if (dir != null) requireNotNull(decodeVisual(dir.resolve("$i.png").path,textureLimit))
                    else builtinTexture("$ROOT/texture_0$i.png")
                try {
                    bindTexture(handle, i)
                    GLUtils.texImage2D(GLES20.GL_TEXTURE_2D, 0, bitmap, 0)
                    check(GLES20.glGetError() == GLES20.GL_NO_ERROR) { "纹理加载失败" }
                } finally { bitmap.recycle() }
            }
            modelId = id
            patches = emptyList()
            lips = motion.lips.map { motion.ids.indexOf(it) }.filter { it >= 0 }.toIntArray()
            outfit = null
    }

    fun resize(w: Int, h: Int) {
        width = w
        height = h
        worker.removeCallbacks(this)
        if (visible && handle != 0L && w > 0 && h > 0) worker.post(this)
    }

    fun setVisible(value: Boolean) {
        visible = value
        if (!visible) gyro.listen(false)
        layer.setVisible(visible)
        worker.removeCallbacks(this)
        if (visible && handle != 0L && width > 0 && height > 0) worker.post(this)
    }

    override fun run() {
        if (!visible || handle == 0L) return
        val now = SystemClock.uptimeMillis()
        if (modelId != prefs.avatarId() || textureLimit != textureBudget()) {
            try { loadAvatar() } catch (e: Exception) { fallback(e); return }
            catch (e: OutOfMemoryError) { fallback(e); return }
            lastActionNonce = prefs.getLong("action_nonce",0)
        }
        val style = prefs.getString(modelId.slot("outfit"),"{}").orEmpty()
        if (outfit != style) {
            outfit = style
            val design = AvatarOutfit.read(style)
            bowl = modelId == DEFAULT_AVATAR && design.bowl
            val requested = design.patches().take(8)
            if (requested != patches) {
                clearPatches(handle)
                val loaded = mutableListOf<String>()
                for (patch in requested) {
                    val bitmap = runCatching { decodeVisual(app.patchFile(patch).path,textureLimit / 2) }.getOrNull() ?: continue
                    try {
                        bindTexture(handle, 12+loaded.size)
                        GLUtils.texImage2D(GLES20.GL_TEXTURE_2D,0,bitmap,0)
                        if (GLES20.glGetError() == GLES20.GL_NO_ERROR) loaded += patch
                    } finally { bitmap.recycle() }
                }
                patches = loaded
            }
            val colors = design.meshColors(patches)
            dress(handle, colors.keys.toTypedArray(),colors.values.toIntArray())
        }
        val next = prefs.getLong("background_revision", 0)
        if (!floating && revision != next) {
            revision = next
            try { layer.load(prefs.getString("background_path", null).orEmpty(), visible) }
            catch (_: Exception) { backgroundError() }
            catch (_: OutOfMemoryError) { backgroundError() }
        }
        gyro.listen(prefs.getBoolean("gyro", false))
        val nonce = prefs.getLong("action_nonce", 0L)
        if (nonce != lastActionNonce) {
            lastActionNonce = nonce
            val name = prefs.getString("active_action", null)
            val action = prefs.actions().find { it.id == name && it.enabled }
            motion.setAction(action, now / 1000.0)
            if (action != null) AvatarSound.trigger(app.applicationContext,action,nonce,modelId)
        }
        val event = FishReactions.latest
        if (event!=null && event.time!=lastReaction && event.avatar==modelId) {
            lastReaction=event.time
            val age=SystemClock.elapsedRealtime()-event.time
            if (age in 0L until event.action.duration.toLong()) motion.setAction(event.action,(now-age)/1000.0)
        }
        val values = motion.sample(now / 1000.0, gyro)
        if (bowl) values[motion.ids.indexOf("Param89")] = 1f
        val mouth = AvatarSound.mouth()
        if (mouth >= 0f) for (i in lips) values[i] = mouth
        try { layer.draw(width, height, prefs.getBoolean("flip_x", false), prefs.getBoolean("flip_y", false)) }
        catch (_: RuntimeException) { backgroundError() }
        val top = if (floating) 0 else try { bubble.prepare(width,height,modelId==DEFAULT_AVATAR) }
            catch (_: RuntimeException) { bubble.close(); AvatarBubble.current.value = null; 0 }
            catch (_: OutOfMemoryError) { bubble.close(); AvatarBubble.current.value = null; 0 }
        val drawn = draw(handle, width, height, values, top)
        bubble.draw(width,height)
        if (!drawn || !eglSwapBuffers(display, surface)) {
            fallback(IllegalStateException("模型绘制失败"))
        } else worker.postAtTime(this, now + if (ValueAnimator.areAnimatorsEnabled()) Performance.current.frameMs else 250L)
    }

    private fun fallback(error: Throwable) {
        Log.w("Dafeiyu", "使用静态头像", error)
        close()
        failed()
    }

    fun close() {
        worker.removeCallbacks(this)
        gyro.listen(false)
        if (display == EGL_NO_DISPLAY) return
        layer.close()
        bubble.close()
        if (handle != 0L) release(handle)
        handle = 0L
        eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT)
        if (surface != EGL_NO_SURFACE) eglDestroySurface(display, surface)
        if (context != EGL_NO_CONTEXT) eglDestroyContext(display, context)
        eglTerminate(display)
        eglReleaseThread()
        display = EGL_NO_DISPLAY
    }

    private fun backgroundError() {
        layer.close()
        prefs.edit().putLong("background_failed", revision).apply()
    }
}
