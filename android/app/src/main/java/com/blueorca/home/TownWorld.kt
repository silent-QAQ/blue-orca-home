package com.blueorca.home

import org.json.JSONObject
import kotlin.math.abs

internal data class GridPoint(val x: Int, val y: Int) {
    val chunk get() = GridPoint(x / 120, y / 120)
    val key get() = "$x,$y"
    fun near(other: GridPoint) = abs(x - other.x) + abs(y - other.y) <= 1
    fun inPlot(origin: GridPoint) = x - origin.x in 0..15 && y - origin.y in 0..15
    fun payload() = JSONObject().put("x", x).put("y", y)
}

internal class TownView(center: GridPoint) {
    val left = (center.x - 30).coerceIn(0, 9940)
    val top = (center.y - 16).coerceIn(0, 9968)
    val chunks = buildList {
        for (cy in top / 120..(top + 31) / 120)
            for (cx in left / 120..(left + 59) / 120) add(GridPoint(cx, cy))
    }

    fun hit(x: Int, y: Int): GridPoint? =
        if (x in 0..959 && y in 28..539) GridPoint(left + x / 16, top + (y - 28) / 16) else null
}

internal class TownChunk private constructor(
    private val width: Int,
    private val tiles: ByteArray,
    val decorations: Map<GridPoint, Int>,
) {
    fun tile(p: GridPoint) = tiles[p.y % 120 * width + p.x % 120].toInt()

    companion object {
        fun parse(data: JSONObject, world: String, pos: GridPoint): TownChunk {
            val width = data.getInt("width")
            val height = data.getInt("height")
            val tiles = data.getJSONArray("tiles")
            require(data.getString("world_id") == world && pos.x == data.getInt("chunk_x") &&
                pos.y == data.getInt("chunk_y") && width == minOf(120, 10000 - pos.x * 120) &&
                height == minOf(120, 10000 - pos.y * 120) && tiles.length() == width * height)
            return TownChunk(width, ByteArray(tiles.length()) { tiles.getInt(it).toByte() },
                data.rows("decorations").associate { it.point() to it.getInt("kind") })
        }
    }
}

private fun JSONObject.point(x: String = "x", y: String = "y") = GridPoint(getInt(x), getInt(y))
internal fun JSONObject.rows(key: String): List<JSONObject> {
    val array = optJSONArray(key) ?: return emptyList()
    return List(array.length()) { array.getJSONObject(it) }
}

internal data class TownCrop(val id: Int, val name: String, val wet: Boolean, val seed: Int,
    val seconds: Int, val price: Int, val multiplier: Int)
internal data class TownField(val wet: Boolean, val crop: Int?, val ready: Long)
internal data class TownBatch(val id: String, val crop: Int, val expires: Long)
internal data class TownPlot(val id: String, val origin: GridPoint, val position: GridPoint,
    val online: Boolean, val exterior: List<Int>, val sprite: String?, val fields: Map<GridPoint, TownField>)

internal fun JSONObject.colors(key: String): List<Int> {
    val cells = optJSONArray(key) ?: return emptyList()
    return List(cells.length()) { cells.getInt(it) }
}

private fun JSONObject.plot(): TownPlot {
    val fields = (optJSONObject("farm") ?: this).optJSONObject("fields") ?: JSONObject()
    return TownPlot(getString("id"), point("ox", "oy"), point(), optBoolean("online"),
        colors("exterior"), nullableString("sprite"), fields.keys().asSequence().associate { key ->
            val field = fields.getJSONObject(key)
            val plant = field.optJSONObject("plant")
            GridPoint(key.substringBefore(',').toInt(), key.substringAfter(',').toInt()) to
                TownField(field.getBoolean("wet"), plant?.getInt("crop"), plant?.getLong("ready") ?: 0)
        })
}

internal fun JSONObject.nullableString(key: String): String? =
    if (isNull(key)) null else optString(key).takeIf { it.isNotBlank() && it != "null" }

internal data class TownRoom(val position: GridPoint, val layer: Int, val cells: List<Int>,
    val furniture: Map<GridPoint, String>)

internal class TownWorld private constructor(body: JSONObject) {
    val now = body.getLong("now")
    val name = body.optString("name")
    val visits = body.optString("visits", "private")
    val inbox = body.rows("inbox")
    val ledger = body.rows("ledger")
    val bountyEarned = body.optLong("bounty_earned")
    val self = body.plot()
    val plots = body.rows("near").map { it.plot() } + self
    val room = body.optJSONObject("room")?.let { room ->
        TownRoom(room.point(), room.getInt("layer"), room.colors("cells"),
            room.rows("objects").associate { it.point() to it.getString("kind") })
    }
    val crops = body.rows("crops").associate { c ->
        val id = c.getInt("id")
        id to TownCrop(id, c.getString("name"), c.getBoolean("wet"), c.getInt("seed"),
            c.getInt("seconds"), c.getInt("price"), c.getInt("multiplier"))
    }
    val bag = body.getJSONObject("farm").rows("bag").map {
        TownBatch(it.getString("id"), it.getInt("crop"), it.getLong("expires"))
    }
    val income = body.getJSONObject("farm").getLong("income")
    val economy = body.getJSONObject("economy")
    val costs = body.getJSONObject("costs")
    val terrain = body.optJSONObject("terrain") ?: JSONObject()

    companion object {
        fun parse(body: JSONObject) = TownWorld(body)
    }
}
