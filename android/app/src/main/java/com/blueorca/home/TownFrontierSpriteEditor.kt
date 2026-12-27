package com.blueorca.home

import android.graphics.Bitmap
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.Button
import androidx.compose.material3.FilterChip
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import java.io.ByteArrayOutputStream
import kotlin.math.abs
import kotlin.math.floor
import kotlin.math.roundToInt

@Composable
internal fun FrontierSpriteEditor(busy: Boolean, upload: (ByteArray) -> Unit) {
    val pixels = remember { mutableStateMapOf<Int, Int>() }
    var hex by remember { mutableStateOf("42566B") }
    var erase by remember { mutableStateOf(false) }
    val rgba = hex.takeIf { it.length == 6 }?.toIntOrNull(16)?.or(0xFF000000.toInt())
    val ink by rememberUpdatedState(if (erase) 0 else rgba)
    Text("32×32 像素 · 透明底 · 每张画稿占用一个贴图名额")
    TownRow {
        FilterChip(!erase, { erase = false }, { Text("画笔") }, enabled = !busy)
        FilterChip(erase, { erase = true }, { Text("橡皮") }, enabled = !busy)
    }
    OutlinedTextField(hex, { hex = it.take(6) }, Modifier.fillMaxWidth(), singleLine = true,
        enabled = !busy && !erase, isError = rgba == null && !erase, label = { Text("画笔颜色（6 位 RGB）") })
    Canvas(Modifier.fillMaxWidth().aspectRatio(1f).pointerInput(busy) {
        if (busy) return@pointerInput
        awaitEachGesture {
            val down = awaitFirstDown()
            fun point(pos: Offset): Pair<Int, Int>? {
                val x = floor(pos.x / size.width * 32).toInt()
                val y = floor(pos.y / size.height * 32).toInt()
                return if (x in 0..31 && y in 0..31) x to y else null
            }
            fun line(from: Pair<Int, Int>, to: Pair<Int, Int>) {
                val value = ink ?: return
                val dx = to.first - from.first
                val dy = to.second - from.second
                val length = maxOf(abs(dx), abs(dy), 1)
                for (i in 0..length) {
                    val x = from.first + (dx * i.toFloat() / length).roundToInt()
                    val y = from.second + (dy * i.toFloat() / length).roundToInt()
                    val index = y * 32 + x
                    if (value == 0) pixels.remove(index) else pixels[index] = value
                }
            }
            var last = point(down.position)
            last?.let { line(it, it) }
            down.consume()
            while (true) {
                val change = awaitPointerEvent().changes.firstOrNull { it.id == down.id } ?: break
                if (!change.pressed) break
                val next = point(change.position)
                if (next != null) line(last ?: next, next)
                last = next
                change.consume()
            }
        }
    }) {
        val side = size.width / 32
        for (y in 0..31) for (x in 0..31) {
            val argb = pixels[y * 32 + x]
            val color = if (argb != null) Color(argb) else
                if ((x + y) % 2 == 0) Color(0xFFE4E4E9) else Color(0xFFCBCBD3)
            drawRect(color, Offset(x * side, y * side), Size(side, side))
        }
    }
    Button({
        val bitmap = Bitmap.createBitmap(IntArray(1024) { pixels[it] ?: 0 }, 32, 32, Bitmap.Config.ARGB_8888)
        val png = ByteArrayOutputStream()
        try { if (bitmap.compress(Bitmap.CompressFormat.PNG, 100, png)) upload(png.toByteArray()) }
        finally { bitmap.recycle() }
    }, enabled = !busy && pixels.isNotEmpty()) { Text("加入贴图草稿") }
}
