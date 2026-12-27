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

internal data class FrontierTarget(val x: Int, val y: Int, val tile: Int, val farm: JSONObject?, val objectKind: Int?)

private class FrontierMapChunk(body: JSONObject, world: String, epoch: Long, cx: Int, cy: Int) {
    val x = cx * ChunkSide - Edge
    val y = cy * ChunkSide - Edge
    val width = minOf(ChunkSide, Edge - x)
    val height = minOf(ChunkSide, Edge - y)
    val tiles: IntArray
    val layers: List<List<JSONObject>>
    init {
        require(body.getString("world_id") == world && body.getLong("view_epoch") == epoch &&
            body.getInt("chunk_x") == cx && body.getInt("chunk_y") == cy &&
            body.getInt("origin_x") == x && body.getInt("origin_y") == y &&
            body.getInt("width") == width && body.getInt("height") == height)
        val cells = body.getJSONArray("tiles")
        require(cells.length() == width * height)
        tiles = IntArray(cells.length()) { cells.getInt(it) }
        layers = listOf("decorations", "farm_cells", "home_cells", "market_cells", "facility_cells", "residents")
            .map { body.rows(it).filter { cell -> cell.optInt("x", Int.MIN_VALUE) in x until x + width &&
                cell.optInt("y", Int.MIN_VALUE) in y until y + height } }
    }
}

@Composable
internal fun FrontierMap(base: String, token: String, state: JSONObject,
    spriteFetch: suspend (String) -> ByteArray, onSelect: (FrontierTarget) -> Unit,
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
    LaunchedEffect(base, token, resident, world, epoch, visible) {
        cache.keys.retainAll(visible.toSet())
        var refresh = false
        while (true) {
            var missed = false
            for (pos in visible) {
                if (!refresh && pos in cache) continue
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
            refresh = true
        }
    }
    val context = LocalContext.current
    val defaultSprite = remember(context) {
        runCatching { context.assets.open("resident-default.png").use { decodeSprite(readTownSprite(it))?.asImageBitmap() } }.getOrNull()
    }
    val frame = frontierSpriteFrame(base, resident, token, state, self, spriteFetch)
    val sprite = frame?.image ?: defaultSprite
    val actors = remember(resident, world, epoch) { mutableStateMapOf<String, FrontierSpriteFrame>() }
    val visibleResidents = visible.flatMap { cache[it]?.layers?.lastOrNull().orEmpty() }
        .filter { it.optInt("x") in left until left + Columns && it.optInt("y") in top until top + Rows }
        .distinctBy { it.optString("id") }
    for (actor in visibleResidents) {
        val id = actor.optString("id")
        val manifest = actor.optJSONObject("appearance")
        if (id.isNotBlank() && manifest != null) {
            val actorState = remember(id, actor.optLong("appearance_version"), manifest) {
                JSONObject().put("appearance", manifest).put("appearance_version", actor.optLong("appearance_version"))
            }
            val actorFrame = frontierSpriteFrame(base, id, token, actorState,
                GridPoint(actor.optInt("x"), actor.optInt("y")), spriteFetch)
            if (actorFrame != null) actors[id] = actorFrame else actors.remove(id)
        } else actors.remove(id)
    }
    actors.keys.retainAll(visibleResidents.map { it.optString("id") }.toSet())
    val weather = when (state.optJSONObject("weather")?.optString("current")) {
        "sunny" -> "晴天"
        "rain" -> "雨天"
        "fog" -> "雾天"
        "starlight" -> "星光"
        else -> "天气未知"
    }
    Text("$weather · ${self.x}, ${self.y}" + if (error) " · 地图加载失败，正在重试" else "")
    Canvas(Modifier.fillMaxWidth().aspectRatio(960f / 512f).pointerInput(left, top, cache.keys.toList()) {
        detectTapGestures { tap ->
            val x = left + (tap.x / size.width * Columns).toInt().coerceIn(0, Columns - 1)
            val y = top + (tap.y / size.height * Rows).toInt().coerceIn(0, Rows - 1)
            val chunk = cache[GridPoint((x + Edge) / ChunkSide, (y + Edge) / ChunkSide)] ?: return@detectTapGestures
            val farm = chunk.layers[1].firstOrNull { it.optInt("x") == x && it.optInt("y") == y }
            val objectKind = chunk.layers[0].firstOrNull { it.optInt("x") == x && it.optInt("y") == y }?.optInt("kind")
            onSelect(FrontierTarget(x,y,chunk.tiles[(y-chunk.y)*chunk.width+x-chunk.x],farm,objectKind))
        }
    }) {
        val step = size.width / Columns
        fun tile(x: Int, y: Int, color: Color, inset: Float = 0f) {
            drawRect(color, Offset((x - left + inset) * step, (y - top + inset) * step),
                Size((1f - 2 * inset) * step, (1f - 2 * inset) * step))
        }
        drawRect(Color(0xFF1D2932))
        for (y in top until top + Rows) for (x in left until left + Columns) {
            val pos = GridPoint((x + Edge) / ChunkSide, (y + Edge) / ChunkSide)
            val chunk = cache[pos] ?: continue
            val ground = chunk.tiles[(y - chunk.y) * chunk.width + x - chunk.x]
            tile(x, y, Terrain.getOrElse(ground) { Color(0xFF46565A) })
        }
        for (pos in visible) cache[pos]?.layers?.forEachIndexed { kind, entries ->
            for (entry in entries) {
                val x = entry.getInt("x")
                val y = entry.getInt("y")
                if (x !in left until left + Columns || y !in top until top + Rows) continue
                val color = when (kind) {
                    0 -> when (entry.optInt("kind")) {
                        in 0..9 -> Color(0xFF2C653B)
                        in 25..31 -> Color(0xFF757279)
                        else -> Color(0xFFFFBAD7)
                    }
                    1 -> Color(0xFF86543D)
                    2 -> if (entry.optBoolean("door")) Color(0xFFF4CC87) else Color(0xFF946D9D)
                    3 -> Color(0xFFC78C46)
                    4 -> Color(0xFF476B92)
                    else -> Color(0xFFEC8588)
                }
                tile(x, y, color, if (kind == 0 || kind == 5) 0.22f else 0.08f)
            }
        }
        for (actor in visibleResidents) {
            val image = actors[actor.optString("id")]?.image ?: continue
            val px = actor.optInt("x")
            val py = actor.optInt("y")
            val pixels = (step * 2).toInt().coerceAtLeast(1)
            val x = ((px - left - 0.5f) * step).toInt()
            val y = ((py - top - 1f) * step).toInt()
            clipRect {
                scale(if (actors[actor.optString("id")]?.mirror == true) -1f else 1f, 1f,
                    Offset(x + pixels / 2f, y + pixels / 2f)) {
                    drawImage(image, dstOffset = IntOffset(x,y), dstSize = IntSize(pixels,pixels),
                        filterQuality = FilterQuality.None)
                }
            }
        }
        if (sprite == null) tile(self.x, self.y, Color.White, 0.15f) else {
            val pixels = (step * 2).toInt().coerceAtLeast(1)
            val x = ((self.x - left - 0.5f) * step).toInt()
            val y = ((self.y - top - 1f) * step).toInt()
            clipRect {
                scale(if (frame?.mirror == true) -1f else 1f, 1f, Offset(x + pixels / 2f, y + pixels / 2f)) {
                    drawImage(sprite, dstOffset = IntOffset(x, y), dstSize = IntSize(pixels, pixels), filterQuality = FilterQuality.None)
                }
            }
        }
    }
}
