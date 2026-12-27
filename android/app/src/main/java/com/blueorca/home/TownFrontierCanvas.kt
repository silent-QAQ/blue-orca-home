package com.blueorca.home

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.Button
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import org.json.JSONArray
import kotlinx.coroutines.ensureActive
import org.json.JSONObject
import kotlin.math.abs
import kotlin.math.floor

private val CanvasTitles = mapOf("exterior" to "外观", "f1" to "一层", "f2" to "二层", "b1" to "地下层",
    "f3" to "三层", "f4" to "四层", "roof" to "屋顶")
private val CanvasPalette = linkedMapOf("黑" to 0x252738FFL, "白" to 0xF4EFE3FFL, "红" to 0xD9535BFFL,
    "橙" to 0xEC934FFF, "黄" to 0xF2CF65FFL, "绿" to 0x65AD68FFL, "蓝" to 0x579DD2FFL,
    "紫" to 0xA07BC6FFL, "棕" to 0x835D49FFL, "橡皮" to 0L)

internal fun frontierCanvasLayers(home: JSONObject): List<String> {
    val layers = home.optJSONArray("layers") ?: return emptyList()
    return List(layers.length()) { layers.optString(it) }.filter { it in CanvasTitles }
}

internal fun appendCanvasHistory(current: JSONObject, page: JSONObject): JSONObject? {
    if (current.getString("layer") != page.getString("layer") ||
        current.getLong("version") != page.getLong("version")) return null
    val cursor = current.optLong("next_before", 0)
    val older = page.rows("history")
    if (cursor <= 0 || older.any { it.getLong("sequence") >= cursor }) return null
    val next = page.optLong("next_before", 0)
    if (next != 0L && (next < 0 || next != older.lastOrNull()?.getLong("sequence"))) return null
    val entries = (current.rows("history") + older).distinctBy { it.getLong("sequence") }
    return JSONObject().apply {
        current.keys().forEach { key -> put(key, current.get(key)) }
        put("history", JSONArray(entries))
        put("next_before", page.opt("next_before") ?: JSONObject.NULL)
    }
}

internal fun currentCanvasPreview(canvas: JSONObject, preview: JSONObject?): JSONObject? {
    if (preview == null || preview.optString("layer") != canvas.getString("layer") ||
        preview.optLong("version", -1L) != canvas.getLong("version")) return null
    return preview.optJSONObject("blueprint")
}

internal fun canvasPixels(image: JSONObject, side: Int): Map<Int, Long> {
    // The server already scales offsets for interior layers.
    val offset = image.optJSONObject("offset")
    val dx = offset?.getInt("x") ?: 0
    val dy = offset?.getInt("y") ?: 0
    return image.rows("cells").associate { cell ->
        val x = cell.getInt("x") + dx
        val y = cell.getInt("y") + dy
        (y * side + x) to cell.getLong("rgba")
    }
}

internal suspend fun canvasWrite(payload: JSONObject, request: suspend (String, JSONObject?) -> JSONObject): JSONObject {
    val layer = payload.getJSONObject("args").getString("layer")
    val version = payload.getLong("expected_version")
    val unknown = if (payload.getString("type") == "home.restore")
        "恢复结果未确认，请刷新画布查看。" else "保存结果未确认，请刷新画布核对草稿。"
    fun result(reply: JSONObject): JSONObject? = reply.optJSONObject("result")?.takeIf {
        reply.optBoolean("ok") && it.optString("layer") == layer && it.optLong("version") > version
    }
    try {
        result(request("game/action", payload))?.let { return it }
    } catch (e: java.io.IOException) {
        kotlinx.coroutines.currentCoroutineContext().ensureActive()
    } catch (e: org.json.JSONException) {
        // The server may have committed before the reply was truncated.
    }
    val receipt = try {
        request("game/receipts/" + payload.getString("key"), null)
    } catch (e: TownFailure) {
        if (e.code != "RECEIPT_UNKNOWN") throw e
        null
    } catch (e: java.io.IOException) {
        kotlinx.coroutines.currentCoroutineContext().ensureActive()
        null
    } catch (e: org.json.JSONException) {
        null
    }
    return receipt?.let(::result) ?: throw java.io.IOException(unknown)
}

internal class FrontierDraft(val source: JSONObject) {
    val edits = mutableStateMapOf<Int, Long>()
    val side = source.getInt("size")
    val version = source.getLong("version")
    private val original = canvasPixels(source, side)

    class Review(val version: Long) {
        val choices = mutableStateMapOf<Int, Boolean>()
        val cursor = mutableStateOf(0)
    }

    private var review: Review? = null

    fun reviewFor(serverVersion: Long): Review = review?.takeIf { it.version == serverVersion }
        ?: Review(serverVersion).also { review = it }


    fun conflicts(latest: FrontierDraft): List<Int> = edits.keys.filter { i ->
        val remote = latest.original[i] ?: 0L
        remote != edits[i] && remote != (original[i] ?: 0L)
    }.sorted()

    fun inkAt(i: Int) = original[i] ?: 0L

    private var saving = false

    fun beginSave(): Map<Int, Long> {
        saving = true
        return edits.toMap()
    }

    fun updateRegistration(drafts: MutableMap<String, FrontierDraft>) {
        val layer = source.getString("layer")
        if (edits.isNotEmpty()) drafts[layer] = this
        else if (!saving && drafts[layer] === this) drafts.remove(layer)
    }

    fun finishSave(drafts: MutableMap<String, FrontierDraft>) {
        saving = false
        val layer = source.getString("layer")
        if (edits.isEmpty() && drafts[layer] === this) drafts.remove(layer)
    }

    fun acknowledgeSave(sent: Map<Int, Long>, result: JSONObject, drafts: MutableMap<String, FrontierDraft>) {
        val layer = source.getString("layer")
        if (drafts[layer] !== this || result.optString("layer") != layer ||
            result.optLong("version") <= version) return
        if (edits == sent) {
            drafts.remove(layer)
            edits.clear()
            return
        }
        // Rebase later strokes on the committed image, including an undo to the old color.
        val cells = JSONArray()
        (original + sent).forEach { (i, ink) ->
            if (ink != 0L) cells.put(townData("x" to i % side, "y" to i / side, "rgba" to ink))
        }
        val baseline = townData("layer" to layer, "size" to side,
            "version" to result.getLong("version"), "cells" to cells)
        source.optJSONObject("pixel_origin")?.let { baseline.put("pixel_origin", it) }
        val next = FrontierDraft(baseline)
        for (i in sent.keys + edits.keys) {
            val ink = edits[i] ?: inkAt(i)
            if (ink != next.inkAt(i)) next.edits[i] = ink
        }
        if (next.edits.isEmpty()) drafts.remove(layer) else drafts[layer] = next
    }

    fun expandedTo(latest: JSONObject): FrontierDraft? {
        val size = latest.getInt("size")
        val layer = source.getString("layer")
        if (layer != latest.getString("layer") || size <= side || latest.getLong("version") <= version) return null
        val from = source.optJSONObject("pixel_origin") ?: return null
        val to = latest.optJSONObject("pixel_origin") ?: return null
        fun shift(axis: String): Int? {
            val start = from.opt(axis) as? Int ?: return null
            val end = to.opt(axis) as? Int ?: return null
            if (start !in 0..side || end !in start..size || end - start > size - side) return null
            return end - start
        }
        val dx = shift("x") ?: return null
        val dy = shift("y") ?: return null
        // Move the old baseline with the strokes so concurrent edits remain visible.
        val cells = JSONArray()
        original.forEach { (i, ink) ->
            cells.put(townData("x" to i % side + dx, "y" to i / side + dy, "rgba" to ink))
        }
        val moved = FrontierDraft(townData("layer" to layer, "size" to size, "version" to version,
            "pixel_origin" to to, "cells" to cells))
        edits.forEach { (i, ink) -> moved.edits[(i / side + dy) * size + i % side + dx] = ink }
        return moved
    }

    fun applyReview(latest: JSONObject, drafts: MutableMap<String, FrontierDraft>) {
        val layer = source.getString("layer")
        if (drafts[layer] !== this) return
        val current = review ?: return
        if (current.version != latest.getLong("version")) return
        val merged = merge(latest, current.choices) ?: return
        edits.clear()
        review = null
        if (merged.edits.isEmpty()) drafts.remove(layer) else drafts[layer] = merged
    }

    fun merge(latest: JSONObject, keepLocal: Map<Int, Boolean> = emptyMap()): FrontierDraft? {
        if (side != latest.getInt("size") || source.getString("layer") != latest.getString("layer")) return null
        val next = FrontierDraft(latest)
        for ((i, ink) in edits) {
            val remote = next.inkAt(i)
            if (remote == ink) continue
            if (remote != inkAt(i) && !(keepLocal[i] ?: return null)) continue
            next.edits[i] = ink
        }
        return next
    }
}

private fun inkName(value: Long) = CanvasPalette.entries.find { it.value == value }?.key
    ?: "#" + value.toString(16).padStart(8, '0')

@Composable
internal fun FrontierCanvasPanel(home: JSONObject, canvas: JSONObject, previewData: JSONObject?, busy: Boolean,
    drafts: MutableMap<String, FrontierDraft>, select: (String) -> Unit, loadOlder: (Long) -> Unit,
    preview: (Long?) -> Unit, act: TownAct) {
    val layer = canvas.getString("layer")
    val version = canvas.getLong("version")
    val latestSize = canvas.getInt("size")
    val historical = currentCanvasPreview(canvas, previewData)
    val initial = remember(canvas) { FrontierDraft(canvas) }
    val local = drafts[layer] ?: initial
    val draft = local.edits
    val stale = draft.isNotEmpty() && (local.version != version || local.side != latestSize)
    val displayed = historical ?: if (stale) local.source else canvas
    val side = if (historical != null) latestSize else displayed.getInt("size")
    val saved = remember(displayed, side) { canvasPixels(displayed, side) }
    var brush by remember { mutableStateOf(CanvasPalette.values.first()) }
    var confirmRestore by remember(historical, version) { mutableStateOf(false) }
    val selectedBrush by rememberUpdatedState(brush)
    Text("家园 · ${home.optInt("level")} 级 · ${side}×${side} 格")
    TownRow {
        for (name in frontierCanvasLayers(home)) FilterChip(name == layer, { select(name) },
            { Text(CanvasTitles.getValue(name)) }, enabled = !busy && name != layer)
    }
    if (stale) {
        if (local.side != latestSize) {
            val moved = remember(local, canvas) { local.expandedTo(canvas) }
            if (moved == null) {
                Text("无法确认扩建方向，已保留原尺寸草稿。")
            } else {
                Text("画布已扩建。迁移后请核对笔画，再合并并保存。")
                TextButton({
                    if (drafts[layer] === local) drafts[layer] = moved
                }, enabled = !busy && historical == null) { Text("迁移到扩建后的画布") }
            }
        } else {
            val conflicts = remember(local, canvas) { local.conflicts(initial) }
            val review = local.reviewFor(version)
            val choices = review.choices
            var cursor by review.cursor
            if (conflicts.isNotEmpty()) {
                val i = conflicts[cursor]
                Text("冲突 ${cursor + 1}/${conflicts.size} · 第 ${i / side + 1} 行，第 ${i % side + 1} 列 · 已选 ${choices.size} 格")
                TownRow {
                    FilterChip(choices[i] == true, { choices[i] = true },
                        { Text("本机：${inkName(draft.getValue(i))}") }, enabled = !busy)
                    FilterChip(choices[i] == false, { choices[i] = false },
                        { Text("服务器：${inkName(initial.inkAt(i))}") }, enabled = !busy)
                }
                TownRow {
                    TextButton({ cursor-- }, enabled = !busy && cursor > 0) { Text("上一格") }
                    TextButton({ cursor++ }, enabled = !busy && cursor < conflicts.lastIndex) { Text("下一格") }
                }
            }
            Text("当前显示本机草稿。合并后请检查作品，再手动保存。")
            TextButton({
                local.applyReview(canvas, drafts)
            }, enabled = !busy && choices.size == conflicts.size) { Text("合并到最新版") }
        }
    } else if (historical == null) TownRow {
        for ((label, rgba) in CanvasPalette) FilterChip(brush == rgba, { brush = rgba }, { Text(label) }, enabled = !busy)
    } else Text("正在预览版本 ${historical.getLong("sequence")} 恢复到当前画布的效果，尚未保存。")
    val drawing = if (busy || stale || historical != null) Modifier else Modifier.pointerInput(layer, version, side, local) {
        awaitEachGesture {
            val down = awaitFirstDown()
            fun index(position: Offset): Int? {
                val x = floor(position.x / size.width * side).toInt()
                val y = floor(position.y / size.height * side).toInt()
                return if (x in 0 until side && y in 0 until side) y * side + x else null
            }
            fun paint(i: Int) {
                val value = selectedBrush
                if (value == (saved[i] ?: 0L)) draft.remove(i) else draft[i] = value
                local.updateRegistration(drafts)
            }
            fun stroke(from: Int, to: Int) {
                var x = from % side
                var y = from / side
                val dx = abs(to % side - x)
                val dy = -abs(to / side - y)
                val sx = if (x < to % side) 1 else -1
                val sy = if (y < to / side) 1 else -1
                var error = dx + dy
                while (true) {
                    paint(y * side + x)
                    if (y * side + x == to) break
                    val twice = 2 * error
                    if (twice >= dy) { error += dy; x += sx }
                    if (twice <= dx) { error += dx; y += sy }
                }
            }
            var last = index(down.position)
            last?.let { paint(it) }
            down.consume()
            while (true) {
                val change = awaitPointerEvent().changes.firstOrNull { it.id == down.id } ?: break
                if (!change.pressed) break
                val next = index(change.position)
                if (next != null) stroke(last ?: next, next)
                last = next
                change.consume()
            }
        }
    }
    Canvas(Modifier.fillMaxWidth().aspectRatio(1f).then(drawing)) {
        val step = size.width / side
        for (y in 0 until side) for (x in 0 until side) {
            val i = y * side + x
            val rgba = if (historical == null) draft[i] ?: saved[i] ?: 0L else saved[i] ?: 0L
            val at = Offset(x * step, y * step)
            val cell = Size(step, step)
            drawRect(if ((x + y) % 2 == 0) Color(0xFFCBCBD3) else Color(0xFFE4E4E9), at, cell)
            if (rgba and 255L != 0L) {
                val argb = ((rgba and 255L) shl 24) or (rgba ushr 8)
                drawRect(Color(argb.toInt()), at, cell)
            }
        }
    }
    if (historical == null) {
        TownRow {
            Button({
                val cells = JSONArray()
                draft.toSortedMap().forEach { (i, rgba) -> cells.put(townData("x" to i % latestSize, "y" to i / latestSize, "rgba" to rgba)) }
                act("home.save", townData("layer" to layer, "cells" to cells))
            }, enabled = !busy && !stale && draft.isNotEmpty()) { Text("保存 ${draft.size} 格") }
            TownConfirm("放弃草稿", "放弃本层未保存的笔画并查看服务器版本？", !busy && draft.isNotEmpty()) {
                draft.clear()
                drafts.remove(layer)
            }
        }
        Text(if (draft.isEmpty()) "可点按或拖动画笔。" else "切换楼层时保留草稿，离开社交页前请先保存。")
        val history = canvas.rows("history")
        if (history.isNotEmpty()) Text("历史版本 · 已加载 ${history.size} 条")
        val cursor = canvas.optLong("next_before", 0)
        LazyRow(Modifier.fillMaxWidth()) {
            items(history, key = { it.getLong("sequence") }) { entry ->
                val seq = entry.getLong("sequence")
                TextButton({ preview(seq) }, enabled = !busy && draft.isEmpty()) { Text("版本 $seq") }
            }
            if (cursor > 0) item {
                TextButton({ loadOlder(cursor) }, enabled = !busy && draft.isEmpty()) { Text("加载更早版本") }
            }
        }
    } else TownRow {
        TextButton({ preview(null) }, enabled = !busy) { Text("返回当前") }
        Button({
            if (!confirmRestore) confirmRestore = true
            else act("home.restore", townData("layer" to layer, "sequence" to historical.getLong("sequence")))
        }, enabled = !busy) { Text(if (confirmRestore) "确认恢复为新版本" else "恢复此版本") }
    }
}
