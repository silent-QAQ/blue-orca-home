package com.blueorca.home

import android.content.SharedPreferences
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import kotlin.math.abs
import kotlin.math.hypot

// Match the model scale in live2d.c, not the full wallpaper or chat rectangle.
internal class FishTouch {
    private var tapTime = -1000L
    private var tapX = 0f
    private var tapY = 0f

    fun gesture(w: Int, h: Int, x: Float, y: Float, dx: Float, dy: Float, time: Long, held: Long): String? {
        val unit = minOf(w / 1.06f, h / 1.38f)
        val offset = y - h / 2f - unit*.05f
        if (unit <= 0 || abs(x - w / 2f) > unit * .48f || abs(offset) > unit * .6f) return null
        val double = time - tapTime in 1..330 && hypot(x - tapX, y - tapY) < unit * .1f
        tapTime = -1000L
        if (abs(dy) > unit*.26f && abs(dx) < unit*.12f) return if (dy < 0) "hop" else "bow"
        if (abs(dy) > unit * .08f) return null
        if (abs(dx) > unit * .12f) return if (dx > 0) "look_right" else "look_left"
        if (held >= 500) return "stars"
        if (double) return "hearts"
        tapTime = time
        tapX = x
        tapY = y
        if (offset > unit*.35f) return "dance"
        if (offset > 0 && x > w/2f + unit*.23f) return "shy"
        return if (offset < 0) "wink" else "sway"
    }

    fun play(prefs: SharedPreferences, id: String?) {
        if (id != null && prefs.getBoolean("touch", true)) {
            val enabled = prefs.actions().filter { it.enabled }
            (enabled.find { it.id == id } ?: enabled.firstOrNull()?.takeIf { prefs.avatarId()!=DEFAULT_AVATAR })?.let { prefs.trigger(it.id) }
        }
    }
}

internal fun Modifier.fishTouch(prefs: SharedPreferences, requireEnabled: Boolean = false) = pointerInput(prefs, requireEnabled) {
    val touch = FishTouch()
    awaitEachGesture {
        val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
        if (requireEnabled && !prefs.getBoolean("enabled", true)) return@awaitEachGesture
        while (true) {
            val pointer = awaitPointerEvent(PointerEventPass.Final).changes.singleOrNull() ?: break
            if (pointer.id != down.id || pointer.isConsumed) break
            if (!pointer.pressed) {
                val delta = pointer.position - down.position
                touch.play(prefs, touch.gesture(size.width, size.height, down.position.x, down.position.y,
                    delta.x, delta.y, pointer.uptimeMillis, pointer.uptimeMillis - down.uptimeMillis))
                break
            }
        }
    }
}
