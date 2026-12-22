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
    private val icon = object : ImageView(service) {
        private val circle = Path()
        override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
            super.onSizeChanged(w, h, oldw, oldh)
            circle.reset()
            circle.addCircle(w / 2f, h / 2f, minOf(w, h) / 2f - dp(2), Path.Direction.CW)
        }
        override fun onDraw(canvas: Canvas) {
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
        icon.background = circle("#D7F4F1")
        icon.scaleType = ImageView.ScaleType.CENTER_CROP
        icon.contentDescription = "大肥鱼悬浮球，点击展开，长按语音"
        icon.setOnClickListener { layout(!expanded) }
        icon.setOnLongClickListener { popup("voice"); true }
        val slop = ViewConfiguration.get(service).scaledTouchSlop
        var dx = 0f; var dy = 0f; var startX = 0; var startY = 0; var moved = false
        icon.setOnTouchListener { view, e ->
            if (expanded) return@setOnTouchListener false
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN -> { dx = e.rawX; dy = e.rawY; startX = x; startY = y; moved = false }
                MotionEvent.ACTION_MOVE -> {
                    val mx = e.rawX - dx; val my = e.rawY - dy
                    if (moved || hypot(mx, my) > slop) {
                        moved = true; view.cancelLongPress(); view.isPressed = false
                        x = startX + mx.toInt(); y = startY + my.toInt(); position(size)
                    }
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> if (moved) {
                    prefs.edit().putInt("ball_x", x).putInt("ball_y", y).apply()
                    moved = false
                    return@setOnTouchListener true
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
        prefs.registerOnSharedPreferenceChangeListener(prefsListener)
    }
    fun suspendDisplay(hidden: Boolean) { root.visibility = if (hidden) View.INVISIBLE else View.VISIBLE }
    fun close() {
        prefs.unregisterOnSharedPreferenceChangeListener(prefsListener)
        if (root.parent != null) runCatching { wm.removeViewImmediate(root) }
    }
    fun collapse() = layout(false)
    private fun position(side: Int) {
        val width = metrics.widthPixels; val height = (metrics.heightPixels - dp(48)).coerceAtLeast(size)
        x = x.coerceIn(0, (width - size).coerceAtLeast(0)); y = y.coerceIn(0, height - size)
        params.width = side; params.height = side
        params.x = (x - (side - size) / 2).coerceIn(0, (width - side).coerceAtLeast(0))
        params.y = (y - (side - size) / 2).coerceIn(0, (height - side).coerceAtLeast(0))
        if (root.parent != null) runCatching { wm.updateViewLayout(root, params) }
    }
    private fun popup(mode: String) {
        if (expanded) layout(false)
        val intent = Intent(service, QuickChatActivity::class.java).putExtra("mode", mode)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
        runCatching { service.startActivity(intent) }.onFailure { Toast.makeText(service, "请允许后台弹出界面", Toast.LENGTH_SHORT).show() }
    }
    private fun layout(open: Boolean) {
        expanded = open
        root.removeAllViews()
        val side = if (open) minOf(dp(248), metrics.widthPixels, metrics.heightPixels - dp(48)).coerceAtLeast(size) else size
        position(side)
        if (open) {
            val items = listOf(BallMenu.Entry("对话") { popup("chat") }, BallMenu.Entry("语音") { popup("voice") },
                BallMenu.Entry("截图") { popup("capture") }, BallMenu.Entry("打开") {
                    service.startActivity(Intent(service, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                }, BallMenu.Entry("隐藏") { home.hideBall() }) + BallMenu.entries()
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
                    contentDescription = if (i == 3) "打开大肥鱼之家" else entry.title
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
