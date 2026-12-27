package com.blueorca.home

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import org.json.JSONException
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder

private const val CARDS = "https://api.mcour.homes:26555/api/persona/cards"
private const val ECHO = "https://raw.githubusercontent.com/silent-QAQ/blue-orca-home/" +
    "31fab8b9dcc15fb7b06bd44bfa0b986157bb7a68/crates/bo-plugin/examples/echo/package.json"
internal const val MARKET_PAGE_SIZE = 12

internal data class PersonaQuery(
    val keyword: String = "", val market: String = "", val sort: String = "hot", val page: Int = 1,
) {
    fun url(): String = "$CARDS?page=$page&page_size=$MARKET_PAGE_SIZE&sort=$sort" +
        (if (market.isEmpty()) "" else "&market=$market") +
        (if (keyword.isBlank()) "" else "&q=${URLEncoder.encode(keyword.trim(), "UTF-8")}")
}

internal data class MarketCard(
    val id: String, val title: String, val description: String, val author: String,
    val group: String, val tags: List<String>, val downloads: Int, val featured: Boolean,
)
internal data class PersonaPage(val cards: List<MarketCard>, val total: Int)
internal data class PersonaPreview(val title: String, val prompt: String) {
    fun problem(name: String): String? = when {
        name.isBlank() -> "请填写人格名称"
        name.trim().let { it.codePointCount(0, it.length) > 80 || it.any(Char::isISOControl) } ->
            "名称最多 80 个字符，且不能含控制字符"
        prompt.toByteArray().size > 65_536 -> "提示词超过本地 64 KiB 上限，可复制全文后自行精简。"
        else -> null
    }

    fun create(name: String): JSONObject {
        problem(name)?.let { error(it) }
        // Never pass a public ID, a remote operation or metadata to the local editor.
        return chatRequest("put_persona", "name" to name.trim(), "prompt" to prompt)
    }
}

internal object MarketApi {
    private fun data(response: JSONObject): JSONObject {
        check(response.optBoolean("success")) {
            response.string("message").take(120).ifBlank { "人格市场暂时不可用" }
        }
        return response.getJSONObject("data")
    }

    fun parsePage(response: JSONObject): PersonaPage {
        val data = data(response)
        val cards = data.getJSONArray("items").rows { row ->
            val tags = row.optJSONArray("tags")
            MarketCard(row.getString("public_id"), row.getString("title"), row.string("description"),
                row.string("author"), row.string("group_title"),
                if (tags == null) emptyList() else List(tags.length()) { tags.getString(it) },
                row.optInt("downloads"), row.optBoolean("star"))
        }
        return PersonaPage(cards, data.getInt("total"))
    }

    fun parseDetail(id: String, response: JSONObject): PersonaPreview {
        val row = data(response)
        check(row.opt("public_id") == id) { "人格卡已变更，请刷新列表" }
        val prompt = row.opt("prompt") as? String
        check(!prompt.isNullOrBlank() && '\u0000' !in prompt) { "这张人格卡没有有效的提示词" }
        return PersonaPreview(row.getString("title"), prompt)
    }

    suspend fun list(query: PersonaQuery) = read(query.url(), ::parsePage)

    suspend fun detail(id: String): PersonaPreview {
        check(id.matches(Regex("[a-zA-Z0-9_-]{1,256}"))) { "人格卡编号无效" }
        return read("$CARDS/$id") { parseDetail(id, it) }
    }

    suspend fun echoPackage() = read(ECHO) { pkg ->
        // Only package content crosses into the core. The host chooses the operation and source.
        chatRequest("plugin_preview", "source" to "market", "manifest" to pkg.get("manifest"),
            "wasm_base64" to pkg.get("wasm_base64"), "size" to pkg.get("size"), "sha256" to pkg.get("sha256"))
    }

    private suspend fun <T> read(address: String, parse: (JSONObject) -> T): T = withContext(Dispatchers.IO) {
        val connection = URL(address).openConnection() as HttpURLConnection
        try {
            connection.instanceFollowRedirects = false
            connection.connectTimeout = 10_000
            connection.readTimeout = 15_000
            connection.setRequestProperty("Accept", "application/json")
            val status = connection.responseCode
            check(status in 200..299) {
                if (status == 429) "访问过于频繁，请稍后重试" else "市场请求失败（HTTP $status）"
            }
            val bytes = ByteArrayOutputStream()
            connection.inputStream.use { input ->
                val block = ByteArray(8192)
                while (true) {
                    currentCoroutineContext().ensureActive()
                    val n = input.read(block)
                    if (n < 0) break
                    check(n > 0 && bytes.size() + n <= 512 * 1024) { "市场返回的数据过大" }
                    bytes.write(block, 0, n)
                }
            }
            parse(JSONObject(bytes.toByteArray().decodeToString(throwOnInvalidSequence = true)))
        } catch (_: JSONException) {
            error("市场数据格式异常，请稍后重试")
        } catch (_: IOException) {
            error("暂时无法连接市场，请检查网络后重试")
        } finally {
            connection.disconnect()
        }
    }
}
