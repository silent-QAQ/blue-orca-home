package com.blueorca.home

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL
import java.util.UUID
import java.io.InputStream
import java.io.ByteArrayOutputStream

internal const val TOWN_SPRITE_MAX = 64 * 1024

internal fun townSpriteKey(base: String, resident: String) =
    "${base.trim().trimEnd('/')}/$resident"

internal fun readTownSprite(input: InputStream): ByteArray {
    val result = ByteArrayOutputStream()
    val buffer = ByteArray(4096)
    while (true) {
        val count = input.read(buffer)
        if (count < 0) break
        require(result.size() + count <= TOWN_SPRITE_MAX) { "图片不能超过 64 KiB" }
        result.write(buffer, 0, count)
    }
    return result.toByteArray()
}

internal fun isTownSpritePng(data: ByteArray): Boolean {
    if (data.size !in 33..TOWN_SPRITE_MAX) return false
    val header = java.nio.ByteBuffer.wrap(data)
    return header.long == 0x89504e470d0a1a0aUL.toLong() && header.int == 13 &&
        header.int == 0x49484452 && header.int == 32 && header.int == 32
}

internal data class TownLogin(val accessToken: String, val refreshToken: String, val residentId: String)
internal data class TownMe(val displayName: String, val email: String, val residentId: String?)
internal class TownFailure(val status: Int, message: String, val code: String? = null) : Exception(message)
internal data class TownSnapshot(
    val world: String,
    val town: String,
    val x: Int,
    val y: Int,
    val coins: Long,
    val bio: String,
    val unread: Int,
    val uploads: Boolean,
    val roomOwner: String?,
    val roomLayer: Int?,
    val map: TownWorld,
)


internal class TownApi(private val base: String, private val token: String, accountBase: String = "") {
    private val accountOrigin = accountBase.ifBlank { base }

    init {
        for (address in listOf(base, accountOrigin)) {
            val origin = java.net.URI(address.trim())
            require(origin.scheme == "https" && origin.host != null && origin.userInfo == null &&
                origin.path in listOf("", "/") && origin.query == null && origin.fragment == null) {
                "请输入 HTTPS 服务地址"
            }
        }
    }
    private fun address(path: String, version: Int = 1): String =
        (if (version == 1 && (path.startsWith("auth/") || path == "me")) accountOrigin else base)
            .trim().trimEnd('/') + "/api/v$version/" + path.trimStart('/')

    suspend fun account(mode: TownAuth, email: String, password: String, name: String, code: String): Boolean =
        request("auth/${mode.endpoint}", "POST", null, mode.payload(email, password, name, code)) {
            it.optBoolean("verification_required", false)
        }

    suspend fun login(email: String, password: String): TownLogin = request(
        "auth/login", "POST", null, JSONObject().put("email", email).put("password", password)
    ) { body ->
        TownLogin(body.getString("access_token"), body.getString("refresh_token"), body.getString("resident_id"))
    }

    suspend fun refresh(refreshToken: String): TownLogin = request(
        "auth/refresh", "POST", null, JSONObject().put("refresh_token", refreshToken)
    ) { body ->
        TownLogin(body.getString("access_token"), body.getString("refresh_token"), body.getString("resident_id"))
    }

    suspend fun me(): TownMe = request("me", "GET", token, null) { body ->
        TownMe(body.getString("display_name"), body.getString("email"), body.optString("resident_id").ifBlank { null })
    }

    suspend fun frontier(path: String, payload: JSONObject? = null): JSONObject = request(
        path, if (payload == null) "GET" else "POST", token, payload, version = 2,
    ) { it }

    suspend fun logout() = request("auth/logout", "POST", token, JSONObject()) { Unit }

    suspend fun agentKeys() = request("auth/agent-keys", "GET", token, null) { it.rows("items") }

    suspend fun createAgentKey(name: String, scopes: List<String>) = request(
        "auth/agent-keys", "POST", token, townData("name" to name, "scopes" to org.json.JSONArray(scopes))
    ) { it.getString("key") }

    suspend fun revokeAgentKey(id: String) = request(
        "auth/agent-keys/${android.net.Uri.encode(id)}", "DELETE", token, null
    ) { Unit }

    suspend fun state(join: Boolean = false): TownSnapshot = request(
        if (join) "game/join" else "game/state", if (join) "POST" else "GET",
        token, if (join) JSONObject() else null,
    ) { body ->
        val room = body.optJSONObject("room")
        TownSnapshot(
            world = body.optString("world"),
            town = body.optString("town"),
            x = body.optInt("x"),
            y = body.optInt("y"),
            coins = body.optLong("coins"),
            bio = body.optString("bio"),
            unread = body.optInt("unread"),
            uploads = body.optBoolean("uploads"),
            roomOwner = room?.optString("owner")?.ifBlank { null },
            roomLayer = room?.optInt("layer"),
            map = TownWorld.parse(body),
        )
    }

    suspend fun chunk(world: String, pos: GridPoint): TownChunk {
        require(world.matches(Regex("[a-z0-9_-]{1,48}")) && pos.x in 0..83 && pos.y in 0..83)
        return request("worlds/$world/chunks/${pos.x}/${pos.y}", "GET", null, null) {
            TownChunk.parse(it, world, pos)
        }
    }

    suspend fun feed(channel: String, other: String? = null): TownFeed {
        val query = "social?channel=$channel" + (other?.let { "&other=" + java.net.URLEncoder.encode(it, "UTF-8") } ?: "")
        return request(query, "GET", token, null, parse = ::TownFeed)
    }

    suspend fun frontierFeed(channel: String, other: String? = null): TownFeed {
        val query = "social?channel=$channel" +
            (other?.let { "&other=" + java.net.URLEncoder.encode(it, "UTF-8") } ?: "")
        return request(query, "GET", token, null, version = 2, parse = ::TownFeed)
    }

    suspend fun coop(): JSONObject = request("coop", "GET", token, null) { it }
    suspend fun market(before: Long?): JSONObject =
        request("market" + (before?.let { "?before=$it" } ?: ""), "GET", token, null) { it }
    suspend fun community(section: String): JSONObject =
        request("community/$section", "GET", token, null) { it }

    suspend fun blueprint(layer: Int): TownBlueprint =
        request("game/home/$layer", "GET", token, null) { body ->
            val cells = body.getJSONArray("cells")
            TownBlueprint(layer, body.getInt("revision"), List(cells.length()) { cells.getInt(it) })
        }

    suspend fun action(type: String, payload: JSONObject = JSONObject(), key: UUID = UUID.randomUUID()): JSONObject {
        val body = JSONObject().put("key", key.toString()).put("type", type)
        val keys = payload.keys()
        while (keys.hasNext()) {
            val key = keys.next()
            body.put(key, payload.get(key))
        }
        return request("game/action", "POST", token, body) { it }
    }

    suspend fun uploadSprite(png: ByteArray): String {
        require(isTownSpritePng(png)) { "请选择 32×32 像素的 PNG 图片" }
        val response = rawRequest("files/sprite", "POST", token, png, "image/png")
        return JSONObject(response.decodeToString()).getString("id")
    }

    suspend fun sprite(id: String): ByteArray {
        require(id.matches(Regex("[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}")))
        return rawRequest("files/$id", "GET", token, null, null)
    }

    suspend fun frontierUpload(png: ByteArray): String {
        require(isTownSpritePng(png)) { "请选择 32×32 像素的 PNG 图片" }
        return JSONObject(rawRequest("game/appearance/images", "POST", token, png, "image/png", 2)
            .decodeToString()).getString("asset_id")
    }

    suspend fun frontierSprite(id: String): ByteArray =
        rawRequest("game/appearance/images/${UUID.fromString(id)}", "GET", token, null, null, 2)

    private suspend fun rawRequest(
        path: String,
        method: String,
        bearer: String?,
        payload: ByteArray?,
        contentType: String?,
        version: Int = 1,
    ): ByteArray = withContext(Dispatchers.IO) {
        val connection = URL(address(path, version)).openConnection() as HttpURLConnection
        try {
            connection.requestMethod = method
            connection.instanceFollowRedirects = false
            connection.connectTimeout = 10_000
            connection.readTimeout = 15_000
            connection.setRequestProperty("Accept", "image/png, application/json")
            if (!bearer.isNullOrBlank()) connection.setRequestProperty("Authorization", "Bearer $bearer")
            if (payload != null) {
                connection.doOutput = true
                connection.setRequestProperty("Content-Type", contentType ?: "application/octet-stream")
                connection.outputStream.use { it.write(payload) }
            }
            val status = connection.responseCode
            val stream = if (status in 200..299) connection.inputStream else connection.errorStream
            val bytes = stream?.use { readTownSprite(it) } ?: byteArrayOf()
            if (status !in 200..299) {
                val reason = runCatching { JSONObject(bytes.decodeToString()).let { (it.optJSONObject("error") ?: it).getString("message") } }.getOrNull()
                throw TownFailure(status, reason ?: "小镇服务请求失败（$status）")
            }
            bytes
        } finally {
            connection.disconnect()
        }
    }

    private suspend fun <T> request(
        path: String,
        method: String,
        bearer: String?,
        payload: JSONObject?,
        version: Int = 1,
        parse: (JSONObject) -> T,
    ): T = withContext(Dispatchers.IO) {
        val connection = URL(address(path, version)).openConnection() as HttpURLConnection
        try {
            connection.requestMethod = method
            connection.instanceFollowRedirects = false
            connection.connectTimeout = 10_000
            connection.readTimeout = 15_000
            connection.setRequestProperty("Accept", "application/json")
            if (!bearer.isNullOrBlank()) connection.setRequestProperty("Authorization", "Bearer $bearer")
            if (payload != null) {
                connection.doOutput = true
                connection.setRequestProperty("Content-Type", "application/json")
                connection.outputStream.use { it.write(payload.toString().toByteArray()) }
            }
            val status = connection.responseCode
            val stream = if (status in 200..299) connection.inputStream else connection.errorStream
            val text = stream?.bufferedReader()?.use { it.readText() }.orEmpty()
            if (status !in 200..299) {
                val error = runCatching { JSONObject(text) }.getOrNull()
                val detail = error?.optJSONObject("error") ?: error
                throw TownFailure(status, detail?.optString("message")?.takeIf { it.isNotBlank() }
                    ?: "小镇服务请求失败（$status）", detail?.optString("code"))
            }
            val body = if (text.isBlank()) JSONObject() else JSONObject(text)
            parse(body)
        } finally {
            connection.disconnect()
        }
    }
}
