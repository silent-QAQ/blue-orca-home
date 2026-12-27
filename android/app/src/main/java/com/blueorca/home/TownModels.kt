package com.blueorca.home

import org.json.JSONArray
import org.json.JSONObject

/** Crop in the painter's coordinate space so touches and pixels use the same transform. */
internal class TownCamera(private val view: TownView, pos: GridPoint, room: GridPoint?, zoom: Boolean) {
    val width = if (zoom) 304 else if (room != null) 512 else 960
    val height = if (zoom) 240 else 512
    val left = when {
        room != null -> 224 + (room.x * 16 + 8 - width / 2).coerceIn(0, 512 - width)
        else -> ((pos.x - view.left) * 16 + 8 - width / 2).coerceIn(0, 960 - width)
    }
    val top = 28 + ((room?.y ?: (pos.y - view.top)) * 16 + 8 - height / 2).coerceIn(0, 512 - height)
    fun hit(x: Float, y: Float): GridPoint? {
        if (x < 0 || y < 0 || x >= 1 || y >= 1) return null
        return view.hit(left + (x * width).toInt(), top + (y * height).toInt())
    }
}

internal enum class TownAuth(val title: String, val endpoint: String) {
    Login("登录", "login"), Register("注册", "register"), Verify("验证邮箱", "verify-email"),
    Forgot("找回密码", "forgot-password"), Reset("重置密码", "reset-password"), Resend("重发验证码", "resend-verification");

    fun payload(email: String, password: String, name: String, code: String): JSONObject {
        val data = JSONObject().put("email", email.trim())
        if (this == Register || this == Reset) {
            require(password.codePointCount(0, password.length) >= 8 && password.toByteArray().size <= 512) {
                "密码至少 8 个字符，最多 512 字节"
            }
        }
        return when (this) {
            Register -> data.put("display_name", name.trim()).put("password", password)
            Login -> data.put("password", password)
            Verify -> data.put("code", code.trim())
            Reset -> data.put("code", code.trim()).put("new_password", password)
            Forgot, Resend -> data
        }
    }
}

internal data class TownMember(val id: String, val name: String, val status: String?, val unread: Int, val bio: String)
internal class TownFeed(body: JSONObject) {
    val members = body.rows("members").map {
        TownMember(it.getString("id"), it.getString("name"), it.nullableString("status"), it.optInt("unread"), it.optString("bio"))
    }.sortedBy { when { it.status == "incoming" -> 0; it.unread > 0 -> 1; it.status == "friend" -> 2; else -> 3 } }
    val items = body.rows("items").sortedBy { it.getLong("id") }
    fun unreadThrough(peer: String): Long? = items.filter {
        it.getString("sender") == peer && !it.optBoolean("seen")
    }.maxOfOrNull { it.getLong("id") }
}

internal fun JSONObject.helpAction(me: String): String? {
    val mine = getString("sender") == me
    val worker = nullableString("worker")
    return when {
        optBoolean("closed") -> null
        optInt("reward") == 0 -> if (mine) "close" else null
        mine -> if (worker == null) "cancel" else "pay"
        worker == me -> "withdraw"
        worker == null -> "claim"
        else -> null
    }
}

internal data class TownBlueprint(val layer: Int, val revision: Int, val cells: List<Int>) {
    val side = if (layer == 3) 16 else 32
    init {
        require(layer in -1..3 && revision >= 0 && cells.size == side * side && cells.all { it in 0..15 }) { "蓝图格式无效" }
    }
    fun payload() = JSONObject().put("revision", revision).put("layer", layer).put("cells", JSONArray(cells))
}

internal data class TownDraft(val source: TownBlueprint, val edits: List<TownBlueprint> = emptyList()) {
    val current get() = edits.lastOrNull() ?: source
    fun paint(index: Int, ink: Int): TownDraft {
        if (index !in current.cells.indices || ink !in 0..15 || current.cells[index] == ink) return this
        val next = current.copy(cells = current.cells.toMutableList().apply { this[index] = ink })
        return copy(edits = edits.takeLast(63) + next)
    }
    fun undo() = copy(edits = edits.dropLast(1))
}