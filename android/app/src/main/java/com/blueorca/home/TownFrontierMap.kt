package com.blueorca.home

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import org.json.JSONObject

private const val Edge = 5000
private const val ChunkSide = 120
private const val Columns = 60
private const val Rows = 32
private val Terrain = listOf(0xFF98B866, 0xFFE2C58A, 0xFFA58460, 0xFF5BACC9,
    0xFF376C9F, 0xFFD1B284, 0xFF698751, 0xFF609AA6).map(::Color)

internal data class FrontierTarget(val x: Int, val y: Int, val tile: Int, val farm: JSONObject?,
    val resource: JSONObject?, val home: JSONObject?)

private class FrontierMapChunk(body: JSONObject, world: String, epoch: Long, cx: Int, cy: Int) {
    val x = cx * ChunkSide - Edge
    val y = cy * ChunkSide - Edge
    val width = minOf(ChunkSide, Edge - x)
    val height = minOf(ChunkSide, Edge - y)
    val tiles: IntArray
    val entrances: List<GridPoint>
    val layers: List<List<JSONObject>>
    init {
        require(body.getString("world_id") == world && body.getLong("view_epoch") == epoch &&
            body.getInt("chunk_x") == cx && body.getInt("chunk_y") == cy &&
            body.getInt("origin_x") == x && body.getInt("origin_y") == y &&
            body.getInt("width") == width && body.getInt("height") == height)
        val cells = body.getJSONArray("tiles")
        require(cells.length() == width * height)
        tiles = IntArray(cells.length()) { cells.getInt(it) }
        val villageEntries = body.optJSONArray("village_entries")
        entrances = List(villageEntries?.length() ?: 0) { index ->
            val point = requireNotNull(villageEntries).getJSONArray(index)
            GridPoint(point.getInt(0), point.getInt(1))
        }
        layers = listOf("decorations", "farm_cells", "home_cells", "market_cells", "facility_cells", "residents")
            .map { body.rows(it).filter { cell -> cell.optInt("x", Int.MIN_VALUE) in x until x + width &&
                cell.optInt("y", Int.MIN_VALUE) in y until y + height } }
    }
}

@Composable
internal fun FrontierMap(base: String, token: String, state: JSONObject, towers: List<JSONObject>,
    spriteFetch: suspend (String) -> ByteArray, selection: @Composable (FrontierTarget) -> Unit,
    fetch: suspend (String) -> JSONObject) {
    val place = state.getJSONObject("location")
    val world = place.getString("world_id")
    val resident = state.getString("resident_id")
    val epoch = state.getLong("view_epoch")
    val self = GridPoint(place.getInt("x"), place.getInt("y"))
    val left = (self.x - Columns / 2).coerceIn(-Edge, Edge - Columns)
    val top = (self.y - Rows / 2).coerceIn(-Edge, Edge - Rows)
    val window = state.getJSONObject("window")
    val visible = buildList {
        for (cy in (top + Edge) / ChunkSide..(top + Rows - 1 + Edge) / ChunkSide) {
            for (cx in (left + Edge) / ChunkSide..(left + Columns - 1 + Edge) / ChunkSide) {
                if (cx in window.getInt("min_cx")..window.getInt("max_cx") &&
                    cy in window.getInt("min_cy")..window.getInt("max_cy")) add(GridPoint(cx, cy))
            }
        }
    }
    val latestFetch by rememberUpdatedState(fetch)
    val cache = remember(base, resident, world, epoch) { mutableStateMapOf<GridPoint, FrontierMapChunk>() }
    var error by remember(base, resident, world, epoch) { mutableStateOf(false) }
    val fieldSignature = state.rows("fields").map { field ->
        listOf(field.optInt("x"), field.optInt("y"), field.optBoolean("wet"), field.optJSONObject("plant")?.optInt("crop"))
    }
    LaunchedEffect(base, token, resident, world, epoch, visible, fieldSignature) {
        cache.keys.retainAll(visible.toSet())
        while (true) {
            var missed = false
            for (pos in visible) {
                try {
                    val body = latestFetch("worlds/$world/chunks/${pos.x}/${pos.y}?view_epoch=$epoch")
                    cache[pos] = FrontierMapChunk(body, world, epoch, pos.x, pos.y)
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    missed = true
                }
            }
            error = missed
            delay(if (missed) 4_000 else 12_000)
        }
    }
    val context = LocalContext.current
    val defaultSprite = remember(context) {
        runCatching { context.assets.open("resident-default.png").use { decodeSprite(readTownSprite(it))?.asImageBitmap() } }.getOrNull()
    }
    val frame = frontierSpriteFrame(base, resident, token, state, self, spriteFetch)
    val sprite = frame?.image ?: defaultSprite
    val actors = mutableMapOf<String, FrontierSpriteFrame>()
    val decorations = remember { List(32) { townDecorationBitmap(it).asImageBitmap() } }
    val hudPaint = remember { android.graphics.Paint(android.graphics.Paint.ANTI_ALIAS_FLAG).apply { color = android.graphics.Color.WHITE } }
    val visibleResidents = visible.flatMap { cache[it]?.layers?.lastOrNull().orEmpty() }
        .filter { it.optInt("x") in left until left + Columns && it.optInt("y") in top until top + Rows }
        .distinctBy { it.optString("id") }
    for (actor in visibleResidents) {
        val id = actor.optString("id")
        val manifest = actor.optJSONObject("appearance")
        if (id.isNotBlank() && manifest != null) key(id) {
            val actorState = remember(id, actor.optLong("appearance_version"), manifest) {
                JSONObject().put("appearance", manifest).put("appearance_version", actor.optLong("appearance_version"))
            }
            val actorFrame = frontierSpriteFrame(base, id, token, actorState,
                GridPoint(actor.optInt("x"), actor.optInt("y")), spriteFetch)
            actorFrame?.let { actors[id] = it }
        }
    }
    val weather = when (state.optJSONObject("weather")?.optString("current")) {
        "sunny" -> "晴天"
        "rain" -> "雨天"
        "fog" -> "雾天"
        "starlight" -> "星光"
        else -> "天气未知"
    }
    Text("$weather · ${self.x}, ${self.y}" + if (error) " · 地图加载失败，正在重试" else "")
    var selected by remember(base, resident, world, epoch) { mutableStateOf<GridPoint?>(null) }
    Canvas(Modifier.fillMaxWidth().aspectRatio(960f / 540f).pointerInput(left, top, cache) {
        detectTapGestures { tap ->
            val yPixel = tap.y / size.height * 540f - 28f
            if (yPixel < 0) return@detectTapGestures
            val x = left + (tap.x / size.width * Columns).toInt().coerceIn(0, Columns - 1)
            val y = top + (yPixel / 16f).toInt().coerceIn(0, Rows - 1)
            selected = GridPoint(x, y)
        }
    }) {
        val step = size.width / Columns
        val hud = size.height * 28f / 540f
        fun tile(x: Int, y: Int, color: Color, inset: Float = 0f) {
            drawRect(color, Offset((x - left + inset) * step, hud + (y - top + inset) * step),
                Size((1f - 2 * inset) * step, (1f - 2 * inset) * step))
        }
        fun DrawScope.icon(x: Int, y: Int, kind: Int) {
            val pixels = step.toInt().coerceAtLeast(1)
            drawImage(decorations.getOrNull(kind) ?: return,
                dstOffset = IntOffset(((x - left) * step).toInt(), (hud + (y - top) * step).toInt()),
                dstSize = IntSize(pixels, pixels), filterQuality = FilterQuality.None)
        }
        drawRect(Color(0xFF1D2932))
        for (y in top until top + Rows) for (x in left until left + Columns) {
            val pos = GridPoint((x + Edge) / ChunkSide, (y + Edge) / ChunkSide)
            val chunk = cache[pos] ?: continue
            val ground = chunk.tiles[(y - chunk.y) * chunk.width + x - chunk.x]
            tile(x, y, Terrain.getOrElse(ground) { Color(0xFF46565A) })
        }
        for (tower in towers) {
            val x = tower.optInt("x")
            val y = tower.optInt("y")
            if (x + 15 < left || y + 15 < top || x - 15 >= left + Columns || y - 15 >= top + Rows) continue
            val origin = Offset((x - left - 15) * step, hud + (y - top - 15) * step)
            drawRect(Color(0x303ADFD1), origin, Size(step * 30, step * 30))
            drawRect(Color(0xFF147367), origin, Size(step * 30, step * 30), style = Stroke(step / 6))
            drawCircle(Color(0xFF175D79), step * 1.5f, origin + Offset(step * 15.5f, step * 15.5f))
            tile(x, y, Color(0xFFE5FFFF))
        }
        for (pos in visible) cache[pos]?.layers?.forEachIndexed { kind, entries ->
            if (kind == 5) return@forEachIndexed
            for (entry in entries) {
                val x = entry.getInt("x")
                val y = entry.getInt("y")
                if (x !in left until left + Columns || y !in top until top + Rows) continue
                when (kind) {
                    0 -> icon(x, y, entry.optInt("kind"))
                    1 -> {
                        tile(x, y, when {
                            entry.optBoolean("building") -> Color(0xFFC2AD7A)
                            entry.optBoolean("ditch") -> Color(0xFF39668E)
                            entry.optBoolean("wet") -> Color(0xFF679EAA)
                            else -> Color(0xFF86543D)
                        }, 0.05f)
                        if (!entry.isNull("crop")) icon(x, y, 10 + entry.optInt("crop") % 15)
                    }
                    2 -> {
                        if (entry.isNull("rgba")) {
                            tile(x, y, if (entry.optBoolean("passage")) Color(0xFFDFC8A7) else Color(0xFF946D9D))
                        } else {
                            val rgba = entry.getLong("rgba")
                            val argb = ((rgba and 255L) shl 24) or (rgba ushr 8)
                            tile(x, y, Color(argb.toInt()))
                        }
                        if (entry.optBoolean("door")) {
                            drawRect(Color(0xFFF4CC87), Offset((x - left) * step, hud + (y - top + 0.8f) * step),
                                Size(step, step * 0.2f))
                        }
                    }
                    3 -> tile(x, y, Color(0xFFC78C46), 0.08f)
                    4 -> tile(x, y, Color(0xFF476B92), 0.08f)
                }
            }
        }
        for (pos in visible) for (entry in cache[pos]?.entrances.orEmpty()) {
            tile(entry.x, entry.y, Color(0xFF1D654B))
            tile(entry.x, entry.y, Color(0xFFFDE9A2), 0.2f)
        }
        for (actor in visibleResidents) {
            val image = actors[actor.optString("id")]?.image ?: defaultSprite ?: continue
            val px = actor.optInt("x")
            val py = actor.optInt("y")
            val pixels = (step * 2).toInt().coerceAtLeast(1)
            val x = ((px - left - 0.5f) * step).toInt()
            val y = (hud + (py - top - 1f) * step).toInt()
            clipRect {
                scale(if (actors[actor.optString("id")]?.mirror == true) -1f else 1f, 1f,
                    Offset(x + pixels / 2f, y + pixels / 2f)) {
                    drawImage(image, dstOffset = IntOffset(x,y), dstSize = IntSize(pixels,pixels),
                        filterQuality = FilterQuality.None)
                }
            }
        }
        selected?.let { tile(it.x, it.y, Color(0xAAFFF16D), 0.05f) }
        if (sprite == null) tile(self.x, self.y, Color.White, 0.15f) else {
            val pixels = (step * 2).toInt().coerceAtLeast(1)
            val x = ((self.x - left - 0.5f) * step).toInt()
            val y = (hud + (self.y - top - 1f) * step).toInt().coerceAtLeast(hud.toInt())
            clipRect {
                scale(if (frame?.mirror == true) -1f else 1f, 1f, Offset(x + pixels / 2f, y + pixels / 2f)) {
                    drawImage(sprite, dstOffset = IntOffset(x, y), dstSize = IntSize(pixels, pixels), filterQuality = FilterQuality.None)
                }
            }
        }
        drawRect(Color(0xFF153F43), size = Size(size.width, hud))
        hudPaint.textSize = hud * 0.7f
        val zone = when {
            place.nullableString("tower_id") != null -> "传送塔"
            place.optBoolean("protected") -> "传送塔保护区"
            else -> "野外"
        }
        drawContext.canvas.nativeCanvas.drawText(
            "$weather    ${self.x}, ${self.y}    $zone    ${state.getJSONObject("wallet").optLong("available_coins")} 鲸币",
            step, hud * 0.78f, hudPaint)
    }
    selected?.let { (x, y) ->
        if (x !in left until left + Columns || y !in top until top + Rows) return@let
        val chunk = cache[GridPoint((x + Edge) / ChunkSide, (y + Edge) / ChunkSide)] ?: return@let
        fun cell(layer: Int) = chunk.layers[layer].firstOrNull { it.optInt("x") == x && it.optInt("y") == y }
        selection(FrontierTarget(x, y, chunk.tiles[(y - chunk.y) * chunk.width + x - chunk.x],
            cell(1), cell(0), cell(2)))
    }
}
