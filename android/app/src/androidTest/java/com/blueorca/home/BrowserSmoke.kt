package com.blueorca.home

import android.app.Activity
import android.app.ActivityManager
import android.app.Instrumentation
import android.os.Bundle
import android.os.SystemClock
import com.blueorca.home.ffi.ConnectionInfo
import com.blueorca.home.ffi.initializeStorage
import com.blueorca.home.ffi.saveConnection
import kotlinx.coroutines.runBlocking
import java.nio.file.Files
import org.json.JSONObject
import java.net.InetAddress
import java.net.ServerSocket
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.concurrent.thread

/** Opt-in device smoke test. The caller supplies a loopback HTTPS CONNECT proxy. */
class BrowserSmoke : Instrumentation() {
    private var port = 0
    private var lifecycleOnly = false
    private var modelPort = 0
    private var backgroundPlans = false

    override fun onCreate(arguments: Bundle) {
        super.onCreate(arguments)
        port = arguments.getString("proxy_port")?.toIntOrNull() ?: 0
        lifecycleOnly = arguments.getString("lifecycle_only") == "true"
        modelPort = arguments.getString("model_port")?.toIntOrNull() ?: 0
        backgroundPlans = arguments.getString("background_plans") == "true"
        start()
    }

    private fun request(op: String, id: String, proxyPort: Int = port): String? {
        val data = JSONObject().put("op", op).put("id", id)
        if (op == "start") {
            data.put("url", "https://example.com/")
                .put("port", proxyPort)
                .put("prepare_video", "true")
                .put("script", "({url: location.href, title: document.title, text: document.body.innerText})")
        }
        return OffscreenBrowser.request(data.toString())
    }

    private fun running(): Boolean {
        val manager = targetContext.getSystemService(ActivityManager::class.java)
        return manager.runningAppProcesses.orEmpty().any {
            it.processName == "${targetContext.packageName}:browse"
        }
    }

    private fun await(label: String, duration: Long, condition: () -> Boolean) {
        val end = SystemClock.elapsedRealtime() + duration
        while (!condition()) {
            check(SystemClock.elapsedRealtime() < end) { label }
            SystemClock.sleep(100)
        }
    }

    private fun read(id: String, proxyPort: Int): JSONObject {
        val raw = try {
            check(request("start", id, proxyPort) == null) { "Binding failed: $id" }
            var page: String? = null
            await("No browser result: $id", 30_000) {
                page = request("poll", id)
                page != null
            }
            checkNotNull(page)
        } finally {
            request("stop", id)
        }
        await("Browser process did not exit: $id", 5_000) { !running() }
        return JSONObject(raw)
    }

    private fun verifyProxyFailure() {
        ServerSocket(0, 4, InetAddress.getByName("127.0.0.1")).use { server ->
            val rejected = AtomicBoolean(false)
            val worker = thread(isDaemon = true, name = "browser-smoke-reject-proxy") {
                while (!server.isClosed) {
                    runCatching {
                        server.accept().use { socket ->
                            socket.soTimeout = 2_000
                            val input = socket.getInputStream().bufferedReader(Charsets.US_ASCII)
                            val first = input.readLine()
                            while (!input.readLine().isNullOrEmpty()) { /* drain CONNECT headers */ }
                            if (first?.startsWith("CONNECT example.com:443 ") == true) rejected.set(true)
                            socket.getOutputStream().apply {
                                write("HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                                    .toByteArray(Charsets.US_ASCII))
                                flush()
                            }
                        }
                    }
                }
            }
            try {
                val failure = read("failed-proxy", server.localPort)
                check(rejected.get() && failure.optString("error") == "failed") {
                    "Expected failure from the test proxy, got ${failure.optString("error", "no error")}"
                }
            } finally {
                server.close()
                worker.join(3_000)
            }
        }
    }

    private fun verifyScheduledBrowse() = runBlocking {
        check(modelPort in 1..65535)
        val directory = Files.createTempDirectory(targetContext.cacheDir.toPath(), "browser-plan-").toFile()
        val path = directory.absolutePath
        try {
            initializeStorage(path)
            val provider = ConnectionInfo("smoke", "模拟模型", "openai-compatible",
                "http://127.0.0.1:$modelPort/v1", true, 15u, 0L, false)
            saveConnection(path, provider, false, false, ProviderKey())
            suspend fun call(op: String, vararg fields: Pair<String, Any?>) =
                JSONObject(orcaCall(path, chatRequest(op, *fields)))
            val model = call("put_model", "provider_id" to provider.id, "name" to "fixture").getString("id")
            call("bind", "purpose" to "chat", "model_id" to model)
            call("save_settings", "permission" to "full", "thinking" to false)
            val session = call("put_session", "kind" to "agent", "title" to "网页学习验收",
                "persona_id" to "default", "isolated" to true).getString("id")
            call("add_plan", "session_id" to session, "task" to "定时读取文档示例并保存笔记",
                "minutes" to 5, "delay" to 0)
            check(!running()) { "Browser running before plan" }
            check(call("plan_tick").getBoolean("ran")) { "Plan did not run" }
            await("Browser process did not exit after plan", 5_000) { !running() }
            check(!call("plan_tick").getBoolean("ran")) { "Plan ran twice" }
            call("send", "turn_id" to "recall-browser-plan", "session_id" to session,
                "text" to "还记得 documentation examples 的学习笔记吗？")
        } finally {
            directory.deleteRecursively()
        }
    }

    override fun onStart() {
        val result = Bundle()
        try {
            if (backgroundPlans) {
                verifyBackgroundPlans()
                result.putString("stream", "\nPASS: locked-screen schedule, notification cancellation, and no replay\n")
                finish(Activity.RESULT_OK, result)
                return
            }
            if (modelPort != 0) {
                verifyScheduledBrowse()
                result.putString("stream", "\nPASS: scheduled browser, saved note, and follow-up turn\n")
                finish(Activity.RESULT_OK, result)
                return
            }
            check(port in 1..65535) { "Set -e proxy_port to the device loopback proxy port" }
            check(!running()) { "Browser already running before the first request" }
            try {
                check(request("start", "cancel") == null) { "Binding failed before cancellation" }
                await("Browser process did not start", 5_000) { running() }
            } finally {
                request("stop", "cancel")
            }
            await("Browser process did not exit after cancellation", 5_000) { !running() }
            verifyProxyFailure()
            for (id in if (lifecycleOnly) emptyList() else listOf("first", "second")) {
                val snapshot = read(id, port)
                check(snapshot.optString("url") == "https://example.com/" &&
                    snapshot.optString("title") == "Example Domain" &&
                    snapshot.optString("text").contains("documentation examples")) {
                    "Unexpected page: $id (${snapshot.optString("error", "snapshot mismatch")})"
                }
            }
            result.putString("stream", if (lifecycleOnly) "\nPASS: on-demand start, cancellation exit, and proxy failure exit\n"
                else "\nPASS: two loads after proxy failure, idle exit, and cancellation exit\n")
            finish(Activity.RESULT_OK, result)
        } catch (failure: Exception) {
            result.putString("stream", "\nFAIL: $failure\n")
            finish(Activity.RESULT_CANCELED, result)
        }
    }
}
