package com.blueorca.home

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Rect
import android.util.Base64
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit

private val ground = listOf("#9cbd6b", "#eed199", "#b69968", "#70bcca", "#498ba8", "#d9bf8e",
    "#7da262", "#69a1a9").map(Color::parseColor)
internal val inks = listOf("#ede5d1", "#fff9e7", "#243942", "#936748", "#d79456", "#efbc86",
    "#e96d64", "#a5484d", "#efaac4", "#f6cf51", "#9bc96f", "#438561", "#359491",
    "#7dc7dd", "#4f77ac", "#91618f").map(Color::parseColor)

internal class TownSprites(
    private val default: Bitmap?,
    private val own: Bitmap?,
    private val nearby: Map<String, Bitmap>,
) {
    val self get() = own ?: default
    val selfLoaded get() = own != null
    fun other(id: String?) = id?.let(nearby::get) ?: default
}

internal fun decodeSprite(bytes: ByteArray): Bitmap? {
    if (!isTownSpritePng(bytes)) return null
    return BitmapFactory.decodeByteArray(bytes, 0, bytes.size, BitmapFactory.Options().apply {
        inScaled = false
        inPreferredConfig = Bitmap.Config.ARGB_8888
    })?.takeIf { it.width == 32 && it.height == 32 }
}

@Composable
internal fun rememberTownSprites(base: String, token: String, snapshot: TownSnapshot,
                                 localSprite: String?, showNearby: Boolean): TownSprites {
    val world = snapshot.map
    val context = LocalContext.current
    val defaultSprite = remember(context) {
        runCatching {
            context.assets.open("resident-default.png").use { decodeSprite(it.readBytes()) }
        }.getOrNull()
    }
    val local = remember(localSprite, snapshot.uploads) {
        if (snapshot.uploads || localSprite == null) null else runCatching {
            decodeSprite(Base64.decode(localSprite, Base64.NO_WRAP))
        }.getOrNull()
    }
    val sprites = remember(base, token, snapshot.world, world.self.id, snapshot.uploads) {
        mutableStateMapOf<String, Bitmap>()
    }
    val spriteIds = remember(world, showNearby, snapshot.uploads) {
        buildSet<String> {
            if (snapshot.uploads) {
                world.self.sprite?.let { add(it) }
                if (showNearby && world.room == null) {
                    world.plots.filter { it.online }.mapNotNullTo(this) { it.sprite }
                }
            }
        }
    }
    LaunchedEffect(world, spriteIds, base, token) {
        sprites.keys.retainAll(spriteIds)
        if (spriteIds.isEmpty()) return@LaunchedEffect
        val api = TownApi(base, token)
        val limit = Semaphore(4)
        coroutineScope {
            spriteIds.map { id ->
                async {
                    if (id in sprites) return@async
                    limit.withPermit {
                        if (id in sprites) return@withPermit
                        try {
                            val bitmap = decodeSprite(api.sprite(id)) ?: return@withPermit
                            sprites[id] = bitmap
                        } catch (e: CancellationException) {
                            throw e
                        } catch (_: Exception) {
                            Unit
                        }
                    }
                }
            }.awaitAll()
        }
    }
    val own = if (snapshot.uploads) world.self.sprite?.let(sprites::get) else local
    return TownSprites(defaultSprite, own, sprites)
}

@Composable
internal fun TownCanvas(base: String, sprites: TownSprites, snapshot: TownSnapshot, selected: GridPoint, now: Long,
                       select: (GridPoint) -> Unit) {
    val world = snapshot.map
    val view = remember(world.self.position) { TownView(world.self.position) }
    val loaded = remember(base, snapshot.world) { mutableStateMapOf<GridPoint, TownChunk>() }
    var error by remember { mutableStateOf("") }
    LaunchedEffect(base, snapshot.world, view.chunks, world.room != null) {
        if (world.room != null) return@LaunchedEffect
        loaded.keys.retainAll(view.chunks.toSet())
        val api = TownApi(base, "")
        var refresh = false
        while (true) {
            try {
                for (pos in view.chunks) {
                    if (refresh || pos !in loaded) loaded[pos] = api.chunk(snapshot.world, pos)
                }
                error = ""
                delay(60_000)
                refresh = true
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                error = "地图加载失败，正在重试"
                delay(5_000)
            }
        }
    }
    val paint = remember { Paint().apply { textSize = 17f } }
    val latestSelect by rememberUpdatedState(select)
    var zoom by remember { mutableStateOf(true) }
    val camera = remember(view, world.room, zoom) { TownCamera(view, world.self.position, world.room?.position, zoom) }
    androidx.compose.material3.TextButton(onClick = { zoom = !zoom }) {
        Text(if (zoom) "查看全景" else "放大地图")
    }
    Canvas(Modifier.fillMaxWidth().aspectRatio(camera.width.toFloat() / camera.height).pointerInput(camera) {
        if (world.room == null) detectTapGestures { tap ->
            camera.hit(tap.x / size.width, tap.y / size.height)?.let(latestSelect)
        }
    }) {
        val canvas = drawContext.canvas.nativeCanvas
        canvas.save()
        canvas.clipRect(0f, 0f, size.width, size.height)
        canvas.scale(size.width / camera.width, size.height / camera.height)
        canvas.translate(-camera.left.toFloat(), -camera.top.toFloat())
        TownPainter(canvas, paint, sprites).draw(snapshot, view, loaded, selected, now)
        canvas.restore()
    }
    if (world.room == null && error.isNotEmpty()) Text(error)
}

internal fun townDecorationBitmap(kind: Int): Bitmap {
    val bitmap = Bitmap.createBitmap(16, 16, Bitmap.Config.ARGB_8888)
    TownPainter(Canvas(bitmap), Paint(), TownSprites(null, null, emptyMap())).decoration(kind, 0, 0)
    return bitmap
}

private class TownPainter(
    val canvas: Canvas,
    val paint: Paint,
    private val sprites: TownSprites,
) {
    private fun rect(color: Int, x: Int, y: Int, w: Int = 16, h: Int = 16) {
        paint.color = color
        canvas.drawRect(x.toFloat(), y.toFloat(), (x + w).toFloat(), (y + h).toFloat(), paint)
    }

    fun decoration(k: Int, x: Int, y: Int) {
        when (k) {
            in 0..9 -> {
                rect(inks[3], x + 6, y + 10, 4, 6)
                rect(Color.rgb(34 + k * 8, 106 + k * 5, 66), x + 1, y + 4, 14, 8)
                rect(Color.rgb(63 + k * 9, 155, 82), x + 3, y, 10, 8)
                rect(inks[10], x + 4, y + 2, 4, 2)
            }
            in 10..24 -> {
                rect(inks[11], x + 7, y + 7, 2, 7)
                val color = inks[4 + k % 6]
                rect(color, x + 4, y + 4, 9, 4)
                rect(color, x + 6, y + 2, 4, 9)
                rect(inks[1], x + 7, y + 5, 2, 2)
            }
            else -> {
                rect(inks[2], x + 2, y + 8, 12, 6)
                rect(0xffa2aaa6.toInt(), x + 4, y + 4, 6 + k % 4, 8)
                rect(inks[0], x + 5, y + 5, 4, 2)
            }
        }
    }

    private fun resident(x: Int, y: Int, self: Boolean, spriteId: String?) {
        val bitmap = if (self) sprites.self else sprites.other(spriteId)
        if (bitmap != null) {
            // Terrain highlights use translucent paint; never inherit their alpha.
            paint.alpha = 255
            paint.isFilterBitmap = false
            paint.isAntiAlias = false
            val left = if (self) (x - 8).coerceIn(0, 928) else x - 8
            val top = if (self) (y - 16).coerceAtLeast(28) else y - 16
            canvas.drawBitmap(bitmap, null, Rect(left, top, left + 32, top + 32), paint)
            if (self) rect(inks[9], x + 3, y + 13, 10, 3)
            return
        }
        rect(inks[2], x + 4, y + 8, 9, 7)
        rect(inks[if (self) 6 else 14], x + 3, y + 5, 11, 7)
        rect(inks[5], x + 4, y - 2, 9, 8)
        rect(inks[2], x + 2, y - 5, 13, 4)
        rect(inks[14], x + 4, y - 8, 9, 4)
        for (i in listOf(5, 10)) rect(inks[2], x + i, y + 1, 2, 2)
    }

    fun draw(s: TownSnapshot, view: TownView, chunks: Map<GridPoint, TownChunk>, selected: GridPoint, now: Long) {
        val world = s.map
        val room = world.room
        rect(0xff153f43.toInt(), 0, 0, 960, 540)
        paint.color = Color.WHITE
        val place = room?.let { "室内 ${it.layer} 层   ${it.position.key}" } ?: "${s.town}   ${s.x},${s.y}"
        canvas.drawText("$place     ${s.coins} 鲸币", 12f, 20f, paint)
        canvas.save()
        canvas.clipRect(0, 28, 960, 540)
        if (room != null) {
            for (i in 0 until 1024) {
                rect(inks.getOrElse(room.cells.getOrNull(i) ?: 0) { inks[0] }, 224 + i % 32 * 16, 28 + i / 32 * 16, 15, 15)
            }
            for ((p, kind) in room.furniture) {
                paint.color = inks[3]
                canvas.drawText(kind.take(1), (224 + p.x * 16).toFloat(), (42 + p.y * 16).toFloat(), paint)
            }
            resident(224 + room.position.x * 16, 28 + room.position.y * 16, true, world.self.sprite)
        } else {
            outdoors(world, view, chunks, selected, now)
        }
        canvas.restore()
    }

    private fun outdoors(world: TownWorld, view: TownView, chunks: Map<GridPoint, TownChunk>, selected: GridPoint, now: Long) {
        fun x(p: GridPoint) = (p.x - view.left) * 16
        fun y(p: GridPoint) = 28 + (p.y - view.top) * 16
        fun outline(px: Int, py: Int, width: Int, color: Int) {
            rect(color, px, py, width, 2)
            rect(color, px, py + width - 2, width, 2)
            rect(color, px, py, 2, width)
            rect(color, px + width - 2, py, 2, width)
        }
        for (j in 0..31) for (i in 0..59) {
            val p = GridPoint(view.left + i, view.top + j)
            val chunk = chunks[p.chunk] ?: continue
            val t = if (p.inPlot(world.self.origin)) world.terrain.optInt(p.key, 0) else chunk.tile(p)
            rect(ground.getOrElse(t) { ground[0] }, x(p), y(p))
            val n = (p.x * 31 + p.y * 13) % 10
            rect(0x35ffffff, x(p) + n, y(p) + 4, if (t in 3..4) 6 else 2, 2)
            chunk.decorations[p]?.let { decoration(it, x(p), y(p)) }
        }
        for (plot in world.plots) {
            val px = x(plot.origin)
            val py = y(plot.origin)
            plot.exterior.forEachIndexed { i, color ->
                if (color in 1..15) rect(inks[color], px + i % 16 * 16, py + i / 16 * 16)
            }
            outline(px, py, 256, if (plot === world.self) inks[1] else inks[13])
            for ((p, field) in plot.fields) {
                rect(if (field.wet) ground[4] else inks[3], x(p), y(p))
                for (v in 2..12 step 5) rect(0x44000000, x(p) + 1, y(p) + v, 14, 2)
                field.crop?.let {
                    if (field.ready <= now) decoration(10 + it, x(p), y(p))
                    else rect(inks[10], x(p) + 6, y(p) + 6, 5, 5)
                }
            }
        }
        outline(x(selected), y(selected), 16, Color.WHITE)
        for (plot in world.plots) if (plot.online || plot === world.self)
            resident(x(plot.position), y(plot.position), plot === world.self, plot.sprite)
    }
}
