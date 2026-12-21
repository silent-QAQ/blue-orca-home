package com.blueorca.home

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.net.HttpURLConnection
import java.net.Proxy
import java.net.URL

internal sealed interface SnowPage {
    data class Login(val needsTotp: Boolean = false) : SnowPage
    data class Consent(val version: String, val texts: List<String>) : SnowPage
    data object Password : SnowPage
    data object Retry : SnowPage
    data class Overview(val accounts: List<SnowAccount>) : SnowPage
}

internal data class SnowAccount(val uin: String, val nickname: String, val adapters: List<SnowAdapter>?)
internal data class SnowAdapter(val name: String, val kind: String, val status: String, val detail: String)
internal class SnowFailure(val code: Int, message: String) : IOException(message)

private fun <T> JSONObject.objects(key: String, parse: (JSONObject) -> T): List<T> {
    val array = getJSONArray(key)
    return List(array.length()) { parse(array.getJSONObject(it)) }
}

// Each authenticated client owns one immutable loopback origin. No URL comes from the UI.
internal class SnowLumaClient private constructor(val port: Int, private val token: String?) {
    constructor(port: Int) : this(port, null)
    init { require(port in 1..65535) }

    suspend fun login(password: String, totp: String): SnowLumaClient? {
        val body = JSONObject().put("password", password)
        if (totp.isNotBlank()) body.put("totp", totp.trim())
        val result = request("login", body)
        if (result.optBoolean("needsTotp")) return null
        result.requireSuccess()
        val value = result.getString("token")
        if (!value.matches(Regex("[a-fA-F0-9]{64}"))) throw SnowFailure(0, "管理服务返回的登录凭据无效")
        return SnowLumaClient(port, value)
    }

    suspend fun load(): SnowPage {
        val agreements = request("agreements")
        if (agreements.getBoolean("consentRequired")) {
            val version = agreements.getString("version")
            val docs = agreements.objects("documents") { it.getString("id") to it.getString("text") }
            if (version.isBlank() || docs.map { it.first }.toSet() != setOf("eula", "privacy") ||
                docs.any { it.second.isBlank() }) throw SnowFailure(0, "协议内容不完整，请检查服务端文件")
            return SnowPage.Consent(version, docs.map { it.second })
        }
        if (request("auth/state").getBoolean("mustChangePassword")) return SnowPage.Password
        return overview()
    }

    suspend fun consent(version: String) {
        request("agreements/record-consent", JSONObject().put("version", version)).requireSuccess()
    }

    suspend fun changePassword(old: String, new: String) {
        request("auth/change-password", JSONObject().put("oldPassword", old).put("newPassword", new)).requireSuccess()
    }

    suspend fun logout() = request("logout", JSONObject()).requireSuccess()

    suspend fun overview(): SnowPage.Overview {
        if (request("status").getString("status") != "running") throw SnowFailure(0, "服务未运行")
        val accounts = request("qq-list").objects("list") { it.getString("uin") to it.getString("nickname") }
        val connections = request("connections").objects("list") { account ->
            account.getString("uin") to account.objects("adapters") {
                SnowAdapter(it.getString("name"), it.getString("kind"), it.getString("status"), it.getString("detail"))
            }
        }.toMap()
        return SnowPage.Overview(accounts.map { (uin, name) -> SnowAccount(uin, name, connections[uin]) })
    }

    suspend fun logs() = request("logs?limit=50").objects("list") { it.getString("line").take(2048) }.takeLast(50).reversed()

    private fun JSONObject.requireSuccess() {
        if (!getBoolean("success")) throw SnowFailure(0, optString("message", "请求失败").take(160))
    }

    private suspend fun request(path: String, body: JSONObject? = null): JSONObject = withContext(Dispatchers.IO) {
        val url = URL("http://127.0.0.1:$port/api/$path")
        val http = url.openConnection(Proxy.NO_PROXY) as HttpURLConnection
        try {
            http.instanceFollowRedirects = false
            http.useCaches = false
            http.connectTimeout = 2500
            http.readTimeout = 4500
            http.setRequestProperty("Accept", "application/json")
            if (token != null) http.setRequestProperty("X-SnowLuma-Token", token)
            if (body != null) {
                http.requestMethod = "POST"
                http.doOutput = true
                http.setRequestProperty("Content-Type", "application/json; charset=utf-8")
                // Streaming mode can discard the error body on HTTP 401.
                http.outputStream.use { it.write(body.toString().toByteArray()) }
            }
            val code = http.responseCode
            if (code in 300..399) throw SnowFailure(code, "已拒绝服务重定向，请检查端口")
            val stream = if (code in 200..299) http.inputStream else http.errorStream
            val buffer = ByteArrayOutputStream()
            stream?.use {
                val chunk = ByteArray(8192)
                while (true) {
                    val n = it.read(chunk)
                    if (n < 0) break
                    if (buffer.size() + n > 1024 * 1024) throw SnowFailure(code, "管理服务响应超过 1 MB")
                    buffer.write(chunk, 0, n)
                }
            }
            val text = buffer.toString("UTF-8")
            if (code !in 200..299) {
                val message = runCatching { JSONObject(text).optString("message") }.getOrNull()
                throw SnowFailure(code, message?.takeIf { it.isNotBlank() }?.take(160) ?: "管理服务错误：HTTP $code")
            }
            JSONObject(text)
        } finally {
            http.disconnect()
        }
    }
}
