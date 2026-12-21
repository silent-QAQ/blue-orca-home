package com.blueorca.home

import com.sun.net.httpserver.HttpServer
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import java.net.InetSocketAddress
import java.util.concurrent.CopyOnWriteArrayList

class SnowLumaConsoleTest {
    private val token = "a".repeat(64)
    private val success = """{"success":true,"token":"$token"}"""
    private val requests = CopyOnWriteArrayList<String>()

    private fun withServer(
        reply: (String, JSONObject) -> Pair<Int, String>,
        check: suspend SnowLumaConsole.() -> Unit
    ) {
        val server = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0)
        server.createContext("/api/") { exchange ->
            val path = exchange.requestURI.path.removePrefix("/api/")
            requests.add(path)
            val auth = exchange.requestHeaders.getFirst("X-SnowLuma-Token")
            val input = exchange.requestBody.bufferedReader().use { it.readText() }
            val (status, text) = if (auth != (if (path == "login") null else token)) 401 to "{}"
                else reply(path, JSONObject(input.ifBlank { "{}" }))
            if (status == 307) exchange.responseHeaders.add("Location", "/api/redirected")
            val bytes = text.toByteArray()
            exchange.sendResponseHeaders(status, bytes.size.toLong())
            exchange.responseBody.use { it.write(bytes) }
        }
        server.start()
        try {
            val console = SnowLumaConsole()
            console.editPort(server.address.port.toString())
            runBlocking { console.check() }
        } finally {
            server.stop(0)
        }
    }

    @Test fun onboardingRequiresExplicitConsentBeforePasswordRotation() {
        var accepted = false
        withServer({ path, body ->
            when (path) {
                "login" -> 200 to if (body.optString("totp") == "123456") success else """{"needsTotp":true}"""
                "agreements" -> 200 to """{"version":"v2","consentRequired":${!accepted},"documents":[{"id":"eula","text":"A"},{"id":"privacy","text":"B"}]}"""
                "agreements/record-consent" -> {
                    accepted = body.optString("version") == "v2"
                    200 to """{"success":$accepted}"""
                }
                "auth/state" -> 200 to """{"mustChangePassword":true}"""
                "auth/change-password" -> if (body.optString("oldPassword") != "example")
                    401 to """{"message":"当前密码不正确"}""" else 200 to """{"success":true,"requireRelogin":true}"""
                else -> 404 to "{}"
            }
        }) {
            login("example", "")
            assertEquals(SnowPage.Login(true), page)
            login("example", "123456")
            assertEquals(SnowPage.Consent("v2", listOf("A", "B")), page)
            assertEquals(listOf("login", "login", "agreements"), requests)
            accept()
            assertEquals(SnowPage.Password, page)
            changePassword("incorrect", "New_example!")
            assertEquals(SnowPage.Password, page)
            assertEquals("当前密码不正确", error)
            changePassword("example", "New_example!")
            assertEquals(SnowPage.Login(), page)
            assertFalse(requests.contains("qq-list"))
        }
    }

    @Test fun accountIsolationMalformedResponseAndExpiredSession() {
        var mode = "valid"
        withServer({ path, _ ->
            when (path) {
                "login" -> 200 to success
                "agreements" -> if (mode == "expired") 401 to "{}" else 200 to """{"consentRequired":false}"""
                "auth/state" -> 200 to """{"mustChangePassword":false}"""
                "status" -> 200 to """{"status":"running"}"""
                "qq-list" -> 200 to if (mode == "valid") """{"list":[{"uin":"10001","nickname":"a"},{"uin":"10002","nickname":"b"}]}""" else "{}"
                "connections" -> 200 to """{"list":[{"uin":"10002","adapters":[{"name":"demo","kind":"wsClient","status":"ok","detail":"connected"}]}]}"""
                "logs" -> 200 to """{"list":[{"line":"hello"}]}"""
                else -> 404 to "{}"
            }
        }) {
            login("example", "")
            val initial = port
            editPort("1")
            assertEquals(initial, port)
            val accounts = (page as SnowPage.Overview).accounts
            assertNull(accounts.first().adapters)
            assertEquals("demo", accounts.last().adapters?.single()?.name)
            refresh(showLogs = true)
            assertEquals(listOf("hello"), logs)
            mode = "invalid"
            refresh()
            assertEquals(SnowPage.Retry, page)
            assertNull(logs)
            mode = "expired"
            refresh()
            assertEquals(SnowPage.Login(), page)
            assertNotNull(error)
        }
    }

    @Test fun refusesRedirectsAndOversizeResponses() {
        withServer({ _, body -> if (body.optString("password") == "redirect") 307 to "{}" else 200 to "x".repeat(1048577) }) {
            login("redirect", "")
            assertEquals(listOf("login"), requests)
            assertTrue(error.orEmpty().contains("重定向"))
            login("large", "")
            assertTrue(error.orEmpty().contains("1 MB"))
            assertEquals(SnowPage.Login(), page)
        }
    }
}
