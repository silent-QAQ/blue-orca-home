package com.blueorca.home

import android.content.Context
import android.graphics.*
import android.view.MotionEvent
import android.widget.FrameLayout
import androidx.core.graphics.PathParser
import kotlin.math.*

// Index 0 is centred at twelve o’clock. Drawing and hit testing share these radii.
private const val INNER = .40f
private const val OUTER = .985f
internal const val LABEL_RADIUS = (INNER + OUTER) / 2
internal fun ringIndex(x: Float, y: Float, r: Float, count: Int): Int {
    if (count <= 0 || r <= 0 || hypot(x, y) !in INNER * r..OUTER * r) return -1
    val turns = atan2(x.toDouble(), -y.toDouble()) / (2 * PI)
    return floor((turns + 1) * count + .5).toInt() % count
}

internal class RingWindow(context: Context) : FrameLayout(context) {
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeCap = Paint.Cap.ROUND
        strokeJoin = Paint.Join.ROUND
    }
    private val symbols = listOf(
        "M6 3H18Q21 3 21 6V15Q21 18 18 18H10L5 21V18Q3 17 3 15V6Q3 3 6 3Z M8 9H16 M8 13H13",
        "M9 5A3 3 0 0 1 15 5V11A3 3 0 0 1 9 11Z M5 10V11A7 7 0 0 0 19 11V10 M12 18V22 M9 22H15",
        "M3 8V4H8 M16 4H21V8 M21 16V20H16 M8 20H3V16 M7 8H17V16H7Z",
        "M2 11L12 3L22 11 M5 9V21H10V15H14V21H19V9",
        "M3 3L21 21 M10 5Q17 4 22 12L19 16 M6 7L2 12Q8 21 16 18 M9 10Q7 16 14 15",
        "M3 10V14 M7 6V18 M12 2V22 M17 6V18 M21 10V14",
        "M3 9H7L12 5V19L7 15H3Z M16 9Q19 12 16 15 M19 5Q25 12 19 19",
        "M12 21L4 13C-2 5 8 0 12 7C16 0 26 5 20 13Z",
        "M3 3H10V10H3Z M14 3H21V10H14Z M3 14H10V21H3Z M14 14H21V21H14Z",
        "M12 4V20 M4 12H20"
    ).map { PathParser.createPathFromPathData(it) }
    private var pressedSlice = -1
    private var startedSlice = -1
    var voiceSlice = -1
    var onVoiceDown: () -> Unit = {}
    var press: VoicePress? = null
        private set
    fun beginPress() = VoicePress().also { press = it }
    fun finishPress(send: Boolean) {
        press?.finish(send)
        press = null
    }
    private val count get() = childCount - 1 // The last child is always the central ball.
    init { setWillNotDraw(false) }

    override fun onDraw(canvas: Canvas) {
        if (count <= 0) return
        val r = width / 2f
        val step = 360f / count
        val saved = canvas.save()
        canvas.translate(r, r)
        paint.strokeWidth = (OUTER - INNER) * r
        paint.strokeCap = Paint.Cap.BUTT
        paint.color = Color.rgb(0, 99, 105)
        canvas.drawCircle(0f, 0f, r * LABEL_RADIUS, paint)
        if (pressedSlice >= 0) {
            val mid = r * LABEL_RADIUS
            paint.color = Color.rgb(0, 137, 137)
            canvas.drawArc(-mid, -mid, mid, mid, -90 + (pressedSlice - .5f) * step, step, false, paint)
        }
        paint.strokeCap = Paint.Cap.ROUND
        paint.strokeWidth = r * .009f
        paint.color = 0x88D3FFFF.toInt()
        canvas.drawCircle(0f, 0f, r * OUTER, paint)
        canvas.drawCircle(0f, 0f, r * INNER, paint)
        for (i in 0 until count) {
            val separator = canvas.save()
            canvas.rotate((i - .5f) * step)
            canvas.drawLine(0f, -r * INNER, 0f, -r * OUTER, paint)
            canvas.restoreToCount(separator)
        }
        paint.color = Color.WHITE
        paint.strokeWidth = 1.85f
        val scale = r / 138f
        repeat(count) { index ->
            val angle = 2 * PI * index / count
            val item = canvas.save()
            canvas.translate(sin(angle).toFloat() * r * LABEL_RADIUS, -cos(angle).toFloat() * r * LABEL_RADIUS - r * .085f)
            canvas.scale(scale, scale)
            canvas.translate(-12f, -12f)
            canvas.drawPath(symbols[minOf(index, symbols.lastIndex)], paint)
            canvas.restoreToCount(item)
        }
        canvas.restoreToCount(saved)
    }

    override fun dispatchTouchEvent(event: MotionEvent): Boolean {
        // The menu is rebuilt on down. Keep the gesture on the window, not its removed button.
        if (press != null) {
            when (event.actionMasked) {
                MotionEvent.ACTION_UP -> finishPress(true)
                MotionEvent.ACTION_CANCEL, MotionEvent.ACTION_POINTER_DOWN -> finishPress(false)
                MotionEvent.ACTION_DOWN -> finishPress(false)
            }
            if (event.actionMasked != MotionEvent.ACTION_DOWN) return true
        }
        val r = width / 2f
        val index = ringIndex(event.x - r, event.y - r, r, count)
        if (event.actionMasked == MotionEvent.ACTION_DOWN && index >= 0 && index == voiceSlice) {
            startedSlice = -1
            pressedSlice = -1
            onVoiceDown()
            return true
        }
        if (event.actionMasked == MotionEvent.ACTION_DOWN) startedSlice = index
        if (startedSlice < 0) return super.dispatchTouchEvent(event)
        val click = event.actionMasked == MotionEvent.ACTION_UP && index == startedSlice
        if (event.actionMasked == MotionEvent.ACTION_CANCEL || event.actionMasked == MotionEvent.ACTION_UP || event.pointerCount > 1) {
            startedSlice = -1
        }
        pressedSlice = if (index == startedSlice) index else -1
        invalidate()
        if (click) getChildAt(index)?.performClick()
        return true
    }
}
