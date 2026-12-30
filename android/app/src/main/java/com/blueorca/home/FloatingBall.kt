package com.blueorca.home

import android.content.Context
import android.content.Intent
import android.graphics.Color
import android.graphics.Canvas
import android.graphics.Path
import android.graphics.PixelFormat
import android.graphics.drawable.GradientDrawable
import android.view.*
import android.widget.*
import android.os.Looper
import android.os.Handler
import kotlin.math.*

/** Host-only extension point. Guest adapters must check current permission on invocation. */
internal object BallMenu {
    data class Entry(val title: String, val invoke: () -> Unit)
    private val plugins = linkedMapOf<String, Entry>()
    fun register(id: String, title: String, invoke: () -> Unit): AutoCloseable {
        check(Looper.myLooper() == Looper.getMainLooper())
        require(id.matches(Regex("[a-z0-9._-]{1,64}")) && title.length in 1..4 && title.none { it.isISOControl() })
        require(id !in plugins && plugins.size < 3)
        val entry = Entry(title, invoke)
        plugins[id] = entry
        return AutoCloseable { check(Looper.myLooper() == Looper.getMainLooper()); plugins.remove(id, entry) }
    }
    fun entries() = plugins.map { (id, entry) -> Entry(entry.title) { if (plugins[id] === entry) entry.invoke() } }
}

internal class FloatingBall(private val service: Context, private val home: HomeRuntime) {
    private val wm = requireNotNull(service.getSystemService(WindowManager::class.java))
    private val prefs = service.livePrefs()
    private val metrics get() = service.resources.displayMetrics
    private fun dp(n: Int) = (metrics.density * n).roundToInt()
    private val size = dp(56)
    private val root = RingWindow(service)
    private val caption = VoiceCaption(service, wm)
    private val wave = VoiceWave()
    private var visitor: FishView? = null
    private val dismissVisitor = Runnable { hideVisitor() }
    fun clearReaction() {
        hideVisitor()
        if (!active) clearSubtitle()
    }
    private fun hideVisitor() {
        root.removeCallbacks(dismissVisitor)
        visitor?.let { runCatching { wm.removeViewImmediate(it) } }
        visitor=null
    }
    // A short, touch-through appearance beside the ball when the wallpaper is covered.
    fun react(duration: Int) {
        if (!isShown() || expanded || active || home.visible || AvatarBubble.wallpaperVisible ||
            !prefs.getBoolean("fish_visitor",true)) return
        if (visitor==null) {
            val w=minOf(dp(132),metrics.widthPixels/3)
            val h=w*4/3
            val placement=WindowManager.LayoutParams(w,h,WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
                WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE or WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                    WindowManager.LayoutParams.FLAG_SECURE,PixelFormat.TRANSLUCENT).apply {
                gravity=Gravity.TOP or Gravity.LEFT
                alpha=.76f
                x=(params.x+(size-w)/2).coerceIn(0,(metrics.widthPixels-w).coerceAtLeast(0))
                y=if (params.y>h+dp(20)) params.y-h-dp(6) else params.y+size+dp(6)
            }
            val view=FishView(service,floating=true) { hideVisitor() }
            runCatching { wm.addView(view,placement) }.onFailure { return }
            visitor=view
        }
        root.removeCallbacks(dismissVisitor)
        root.postDelayed(dismissVisitor,duration+450L)
    }
    private var active = false
    private var listening = false
    private val idleBackground = circle("#D7F4F1")
    private val busyBackground = circle("#B5DEFF")
    private val icon = object : ImageView(service) {
        private val circle = Path()
        override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
            super.onSizeChanged(w, h, oldw, oldh)
            circle.reset()
            circle.addCircle(w / 2f, h / 2f, minOf(w, h) / 2f - dp(2), Path.Direction.CW)
        }
        override fun onDraw(canvas: Canvas) {
            if (listening) {
                wave.draw(canvas, width.toFloat())
                postInvalidateOnAnimation()
                return
            }
            val saved = canvas.save()
            canvas.clipPath(circle)
            super.onDraw(canvas)
            canvas.restoreToCount(saved)
        }
    }
    private var expanded = false
    private var x = prefs.getInt("ball_x", metrics.widthPixels - size - dp(12))
    private var y = prefs.getInt("ball_y", metrics.heightPixels / 2)
    private val params = WindowManager.LayoutParams(size, size, WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
        WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or WindowManager.LayoutParams.FLAG_WATCH_OUTSIDE_TOUCH,
        PixelFormat.TRANSLUCENT).apply { gravity = Gravity.TOP or Gravity.LEFT }
    private val prefsListener = android.content.SharedPreferences.OnSharedPreferenceChangeListener { _, key ->
        if (key == "ball_revision") refreshIcon()
    }
    private fun circle(color: String) = GradientDrawable().apply {
        shape = GradientDrawable.OVAL; setColor(Color.parseColor(color)); setStroke(dp(1), Color.WHITE)
    }
    private fun refreshIcon() {
        val file = service.visualFile(Visual.Ball)
        val bitmap = if (file.isFile) decodeVisual(file.path, 192) else null
        if (bitmap == null) icon.setImageResource(R.drawable.dafeiyu) else icon.setImageBitmap(bitmap)
    }
    init {
        icon.background = idleBackground
        icon.scaleType = ImageView.ScaleType.CENTER_CROP
        icon.contentDescription = "大肥鱼悬浮球，点击展开，长按语音"
        icon.setOnClickListener {
            if (active) BallVoiceService.tap() else { caption.clear(); layout(!expanded) }
        }
        root.onVoiceDown = { toggleVoice(false) }
        icon.setOnLongClickListener { icon.isPressed = false; toggleVoice(false); true }
        val slop = ViewConfiguration.get(service).scaledTouchSlop
        var dx = 0f; var dy = 0f; var startX = 0; var startY = 0; var moved = false
        icon.setOnTouchListener { view, e ->
            if (expanded) return@setOnTouchListener false
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN -> { dx = e.rawX; dy = e.rawY; startX = x; startY = y; moved = false }
                MotionEvent.ACTION_MOVE -> {
                    val mx = e.rawX - dx; val my = e.rawY - dy
                    if (moved || hypot(mx, my) > slop) {
                        if (!moved) hideVisitor()
                        moved = true; view.cancelLongPress(); view.isPressed = false
                        x = startX + mx.toInt(); y = startY + my.toInt(); position(size)
                    }
                }
                MotionEvent.ACTION_UP -> {
                    if (root.press != null) root.finishPress(true)
                    if (moved) prefs.edit().putInt("ball_x", x).putInt("ball_y", y).apply()
                    val handled = moved
                    moved = false
                    return@setOnTouchListener handled
                }
                MotionEvent.ACTION_CANCEL -> {
                    if (root.press != null) root.finishPress(false)
                    moved = false
                    return@setOnTouchListener false
                }
            }
            moved
        }
        root.setOnTouchListener { _, event ->
            if (expanded && (event.action == MotionEvent.ACTION_OUTSIDE || event.action == MotionEvent.ACTION_DOWN)) root.post { layout(false) }
            true
        }
    }
    fun show() {
        refreshIcon()
        layout(false)
        wm.addView(root, params)
        if (service is OrcaForegroundService) {
            FishReactions.attach(service,this)
            root.post { FishReactions.refresh() }
        }
        prefs.registerOnSharedPreferenceChangeListener(prefsListener)
    }
    fun suspendDisplay(hidden: Boolean) {
        if (hidden) {
            hideVisitor()
            root.finishPress(false)
            if (active) BallVoiceService.stop()
            caption.clear()
        }
        root.visibility = if (hidden) View.INVISIBLE else View.VISIBLE
        FishReactions.refresh()
    }
    fun close() {
        FishReactions.detach(this)
        if (service is OrcaForegroundService) CompanionService.stop()
        suspendDisplay(true)
        prefs.unregisterOnSharedPreferenceChangeListener(prefsListener)
        if (root.parent != null) runCatching { wm.removeViewImmediate(root) }
    }
    fun collapse() {
        root.finishPress(false)
        layout(false)
    }
    fun pendingPress(id: Long) = root.press?.takeIf { it.id == id && it.held }
    fun toggleVoice(free: Boolean) {
        if (active) { BallVoiceService.stop(); return }
        if (root.press != null) return
        if (expanded) layout(false)
        if (root.visibility != View.VISIBLE) return
        caption.clear()
        startBallVoice(service, free, if (free) null else root.beginPress().id)
    }
    fun voiceState(running: Boolean, recording: Boolean = false) {
        if (expanded) layout(false)
        if (running) hideVisitor()
        active = running
        listening = recording
        wave.reset()
        icon.background = when { recording -> null; running -> busyBackground; else -> idleBackground }
        icon.contentDescription = if (running) "点按结束语音" else "大肥鱼悬浮球，点击展开，长按语音"
        icon.invalidate()
        position(size)
    }
    fun level(value: Float) { wave.level = value }
    fun voiceDescription(stage: String) { icon.contentDescription = "$stage，点按结束语音" }
    fun subtitle(text: String, duration: Long = 4000L, paginate: Boolean = false) {
        if (root.visibility != View.VISIBLE || root.parent == null) return
        caption.show(text, duration, paginate) { position(size) }
    }
    fun clearSubtitle() { caption.clear(); position(size) }
    fun isShown() = root.isShown
    private fun position(side: Int) {
        val width = metrics.widthPixels; val height = (metrics.heightPixels - dp(48)).coerceAtLeast(size)
        x = x.coerceIn(0, (width - size).coerceAtLeast(0)); y = y.coerceIn(0, height - size)
        params.width = side; params.height = side
        params.x = (x - (side - size) / 2).coerceIn(0, (width - side).coerceAtLeast(0))
        params.y = (y - (side - size) / 2).coerceIn(0, (height - side).coerceAtLeast(0))
        if (!expanded && caption.visible) {
            // Make room on the left without overwriting the user's saved position.
            params.x = maxOf(params.x, minOf(dp(184), (width - size).coerceAtLeast(0)))
            caption.place(params.x, params.y + size / 2, height)
        }
        if (root.parent != null) runCatching { wm.updateViewLayout(root, params) }
    }
    private fun popup(mode: String) {
        if (expanded) layout(false)
        val intent = Intent(service, QuickChatActivity::class.java).putExtra("mode", mode)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
        runCatching { service.startActivity(intent) }.onFailure { Toast.makeText(service, "请允许后台弹出界面", Toast.LENGTH_SHORT).show() }
    }
    private fun layout(open: Boolean) {
        if (open) hideVisitor()
        expanded = open
        root.voiceSlice = -1
        root.removeAllViews()
        val side = if (open) minOf(dp(282), metrics.widthPixels, metrics.heightPixels - dp(48)).coerceAtLeast(size) else size
        position(side)
        if (open) {
            val voice = BallMenu.Entry("语音") { subtitle("按住语音键说话，松开发送") }
            val items = listOf(BallMenu.Entry("对话") { popup("chat") }, voice,
                BallMenu.Entry("截图") { popup("capture") }, BallMenu.Entry("打开") {
                    service.startActivity(Intent(service, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                }, BallMenu.Entry("隐藏") { home.hideBall() }, BallMenu.Entry("自由语音") { toggleVoice(true) },
                BallMenu.Entry(prefs.voiceLevel().short) {
                    val next = VoiceLevel.entries[(prefs.voiceLevel().ordinal+1)%VoiceLevel.entries.size]
                    prefs.setVoiceLevel(next)
                    Toast.makeText(service,"壁纸声音 · ${next.title}",Toast.LENGTH_SHORT).show()
                }, BallMenu.Entry(if (CompanionService.running) "停止陪伴" else "陪伴模式") {
                    if (CompanionService.running) CompanionService.stop()
                    else service.startActivity(Intent(service,CompanionActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                }, BallMenu.Entry("应用") { service.showAppPicker() }) + BallMenu.entries()
            root.voiceSlice = items.indexOf(voice)
            val diameter = side / 4
            val r = side * LABEL_RADIUS / 2
            items.forEachIndexed { i, entry ->
                val angle = 2 * PI * i / items.size - PI / 2
                val button = TextView(service).apply {
                    text = entry.title
                    gravity = Gravity.CENTER
                    setTextColor(Color.WHITE)
                    setTextSize(android.util.TypedValue.COMPLEX_UNIT_PX, side * if (entry.title.length > 3) .046f else .056f)
                    setPadding(0, (side * .095f).roundToInt(), 0, 0)
                    contentDescription = when (i) {
                        root.voiceSlice -> "按住说话，松开发送"
                        3 -> "打开大肥鱼之家"
                        6 -> "壁纸声音：${prefs.voiceLevel().title}，点击切换"
                        else -> entry.title
                    }
                    setOnClickListener {
                        layout(false)
                        runCatching { entry.invoke() }.onFailure { Toast.makeText(service, "操作未完成", Toast.LENGTH_SHORT).show() }
                    }
                }
                root.addView(button, FrameLayout.LayoutParams(diameter, diameter).apply {
                    leftMargin = ((side - diameter) / 2 + cos(angle) * r).roundToInt()
                    topMargin = ((side - diameter) / 2 + sin(angle) * r).roundToInt()
                })
            }
        }
        val ballSize = if (open) (side * .36f).roundToInt() else size
        root.addView(icon, FrameLayout.LayoutParams(ballSize, ballSize, Gravity.CENTER))
        root.invalidate()
    }
}

private const val VOICE_BLUE = 0xFF1976ED.toInt()

private class VoiceWave {
    @Volatile var level = 0f
    private val bars = FloatArray(9)
    private val paint = android.graphics.Paint(android.graphics.Paint.ANTI_ALIAS_FLAG).apply {
        strokeCap = android.graphics.Paint.Cap.ROUND
    }
    fun reset() { level = 0f; bars.fill(0f) }
    fun draw(canvas: Canvas, size: Float) {
        val center = size * .5f
        // A travelling envelope of actual microphone samples, quiet when silent.
        for (i in bars.lastIndex downTo 1) bars[i] += (bars[i - 1] - bars[i]) * .48f
        bars[0] += (level - bars[0]) * if (level > bars[0]) .75f else .24f
        for (i in bars.indices) {
            val x = center + (i - 4) * size * .102f
            val half = size * (.024f + bars[i] * (.39f - abs(i - 4) * .047f))
            paint.color = 0xBBFFFFFF.toInt()
            paint.strokeWidth = size * .092f
            canvas.drawLine(x, center - half, x, center + half, paint)
            paint.color = VOICE_BLUE
            paint.strokeWidth = size * .059f
            canvas.drawLine(x, center - half, x, center + half, paint)
        }
    }
}

private class VoiceCaption(context: Context, private val wm: WindowManager) {
    private val handler = Handler(Looper.getMainLooper())
    private val density = context.resources.displayMetrics.density
    private val text = TextView(context).apply {
        setBackgroundColor(Color.TRANSPARENT)
        setTextColor(VOICE_BLUE)
        setShadowLayer(2f * density, 0f, density * .5f, Color.WHITE)
        setTypeface(android.graphics.Typeface.DEFAULT_BOLD)
        textSize = 16f
        gravity = Gravity.RIGHT or Gravity.CENTER_VERTICAL
        maxLines = 4
        val padding = (4 * density).roundToInt()
        setPadding(padding, padding, padding, padding)
    }
    private val params = WindowManager.LayoutParams(1, WindowManager.LayoutParams.WRAP_CONTENT,
        WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
        WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE or
            WindowManager.LayoutParams.FLAG_SECURE, PixelFormat.TRANSLUCENT).apply {
        gravity = Gravity.TOP or Gravity.LEFT
        alpha = .78f
    }
    var visible = false
        private set
    fun show(value: String, duration: Long, paginate: Boolean, position: () -> Unit) {
        handler.removeCallbacksAndMessages(null)
        text.animate().cancel()
        text.alpha = 1f
        visible = true
        val message = value.trim()
        fun page(start: Int) {
            val end = minOf(start + 512, message.length)
            text.ellipsize = if (paginate) null else android.text.TextUtils.TruncateAt.END
            text.text = message.substring(start, end)
            position()
            if (!visible) return
            val lines = text.layout
            val count = if (lines != null && lines.lineCount >= 4) lines.getLineEnd(3) else end - start
            val next = start + count
            if (paginate && count > 0 && next < message.length) {
                handler.postDelayed({ page(next) }, (count * 85L).coerceIn(2400L, 6000L))
            } else handler.postDelayed({
                text.animate().alpha(0f).setDuration(250).withEndAction { clear(); position() }.start()
            }, duration)
        }
        page(0)
    }
    fun place(x: Int, center: Int, height: Int) {
        val gap = (6 * density).roundToInt()
        params.width = minOf((300 * density).roundToInt(), x - 2 * gap).coerceAtLeast(1)
        params.x = (x - gap - params.width).coerceAtLeast(0)
        text.measure(View.MeasureSpec.makeMeasureSpec(params.width, View.MeasureSpec.EXACTLY),
            View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.AT_MOST))
        params.y = (center - text.measuredHeight / 2).coerceIn(0, (height - text.measuredHeight).coerceAtLeast(0))
        runCatching { if (text.parent == null) wm.addView(text, params) else wm.updateViewLayout(text, params) }
            .onFailure { clear() }
    }
    fun clear() {
        visible = false
        handler.removeCallbacksAndMessages(null)
        text.animate().cancel()
        if (text.parent != null) runCatching { wm.removeViewImmediate(text) }
        text.text = ""
    }
}
