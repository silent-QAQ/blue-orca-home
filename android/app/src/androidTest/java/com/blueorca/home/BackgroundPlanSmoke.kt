package com.blueorca.home

import android.app.Instrumentation
import android.app.NotificationManager
import android.content.Intent
import android.os.ParcelFileDescriptor
import android.os.PowerManager
import android.os.SystemClock
import com.blueorca.home.ffi.ConnectionInfo
import com.blueorca.home.ffi.initializeStorage
import com.blueorca.home.ffi.saveConnection
import kotlinx.coroutines.runBlocking
import org.json.JSONArray
import org.json.JSONObject
import java.io.DataInputStream
import java.io.File
import java.net.InetAddress
import java.net.ServerSocket
import java.time.Instant
import java.util.concurrent.CountDownLatch
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference
import kotlin.concurrent.thread

// Run only against a fresh preview data directory. Use the actual activity, service
// and persisted schedule; this fixture never calls plan_tick.
internal fun Instrumentation.verifyBackgroundPlans() = runBlocking {
    val app = targetContext.applicationContext as OrcaApplication
    check(app.packageName == "com.blueorca.home.townpreview")
    val home = app.home
    check(!File(home.path).exists()) { "Use a fresh preview data directory" }
    initializeStorage(home.path)
    val notifications = app.getSystemService(NotificationManager::class.java)
    val power = app.getSystemService(PowerManager::class.java)
    fun epoch() = Instant.now().epochSecond
    fun shell(command: String) = ParcelFileDescriptor.AutoCloseInputStream(
        uiAutomation.executeShellCommand(command)
    ).use { it.readBytes() }
    fun await(label: String, condition: () -> Boolean) {
        val deadline = SystemClock.elapsedRealtime() + 12_000
        while (!condition()) {
            check(SystemClock.elapsedRealtime() < deadline) { label }
            SystemClock.sleep(100)
        }
    }
    fun isVisible(): Boolean {
        var visible = false
        runOnMainSync { visible = home.visible }
        return visible
    }
    fun notification() = notifications.activeNotifications
        .map { it.notification }
        .singleOrNull { it.extras.getCharSequence("android.text") == "长期计划运行中" }
    fun open() {
        shell("input keyevent KEYCODE_WAKEUP")
        shell("wm dismiss-keyguard")
        app.startActivity(Intent(app, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        await("MainActivity did not become visible") { isVisible() }
    }
    suspend fun call(op: String, vararg args: Pair<String, Any?>) = orcaCall(home.path, chatRequest(op, *args))
    val requests = LinkedBlockingQueue<Pair<Long, Boolean>>()
    val fixtureError = AtomicReference<Exception>()
    val release = CountDownLatch(1)
    val lateResponse = CountDownLatch(1)
    ServerSocket(0, 4, InetAddress.getByName("127.0.0.1")).use { server ->
        val worker = thread(isDaemon = true, name = "background-plan-model") {
            try {
                for (round in 1..2) {
                    server.accept().use { socket ->
                        socket.soTimeout = 5_000
                        val input = DataInputStream(socket.getInputStream().buffered())
                        fun header(): String = buildString {
                            while (true) {
                                val next = input.readUnsignedByte()
                                if (next == '\n'.code) break
                                check(length < 8192)
                                append(next.toChar())
                            }
                        }.trimEnd('\r')
                        check(header().startsWith("POST /v1/chat/completions "))
                        var bodySize = 0
                        while (true) {
                            val line = header()
                            if (line.isEmpty()) break
                            if (line.startsWith("Content-Length:", true)) bodySize = line.substringAfter(':').trim().toInt()
                        }
                        check(bodySize in 1..1_000_000)
                        val marker = "BackgroundPlanSmoke$round"
                        val request = ByteArray(bodySize).also(input::readFully).decodeToString()
                        check(marker in request) { "Missing task marker $marker" }
                        requests.add(epoch() to power.isInteractive)
                        val payload = ("data: {\"choices\":[{\"delta\":{\"content\":\"background-result-$round\"}}]}\n\n" +
                            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n" +
                            "data: [DONE]\n\n").toByteArray()
                        if (round == 2) check(release.await(25, TimeUnit.SECONDS))
                        val write = runCatching {
                            val output = socket.getOutputStream()
                            output.write(("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n" +
                                "Connection: close\r\nContent-Length: ${payload.size}\r\n\r\n").toByteArray())
                            output.write(payload)
                            output.flush()
                        }
                        if (round == 1) write.getOrThrow() else lateResponse.countDown()
                    }
                }
            } catch (failure: Exception) {
                fixtureError.set(failure)
            }
        }
        try {
            val provider = ConnectionInfo("background-smoke", "模拟模型", "openai-compatible",
                "http://127.0.0.1:${server.localPort}/v1", true, 60u, 0L, false)
            saveConnection(home.path, provider, false, false, ProviderKey())
            val model = JSONObject(call("put_model", "provider_id" to provider.id, "name" to "fixture")).getString("id")
            call("bind", "purpose" to "chat", "model_id" to model)
            call("save_settings", "thinking" to false)
            val session = JSONObject(call("put_session", "kind" to "agent", "title" to "后台验收",
                "persona_id" to "default", "isolated" to true)).getString("id")
            val first = epoch() + 22
            val second = first + 10
            for ((round, due) in listOf(1 to first, 2 to second)) {
                call("add_plan", "session_id" to session, "task" to "BackgroundPlanSmoke$round",
                    "minutes" to 5, "first_at" to due)
            }
            suspend fun history() = JSONArray(call("history", "session_id" to session))
            suspend fun plans() = JSONArray(call("plans", "session_id" to session))
            open()
            await("Long-term plan notification did not appear") { notification() != null }
            shell("input keyevent KEYCODE_HOME")
            shell("input keyevent KEYCODE_SLEEP")
            await("Screen did not turn off or app stayed visible") { !power.isInteractive && !isVisible() }
            check(epoch() < first) { "Device wasn't locked before the due time" }
            for ((round, due) in listOf(1 to first, 2 to second)) {
                val (seen, interactive) = checkNotNull(requests.poll((due - epoch()).coerceAtLeast(0) + 12, TimeUnit.SECONDS)) {
                    "No request for plan $round: ${fixtureError.get()}"
                }
                check(seen in due..due + 10 && !interactive && !isVisible()) {
                    "Plan $round ran at $seen, expected $due, screen interactive=$interactive"
                }
                if (round == 1) {
                    val deadline = SystemClock.elapsedRealtime() + 8_000
                    while (!history().toString().contains("background-result-1")) {
                        check(SystemClock.elapsedRealtime() < deadline) { "First result was not saved" }
                        SystemClock.sleep(100)
                    }
                }
            }
            val beforeStop = history().toString()
            val action = checkNotNull(notification()?.actions?.singleOrNull { it.title == "停止全部任务" })
            action.actionIntent.send()
            await("Stop action did not remove foreground notification") { notification() == null }
            val deadline = SystemClock.elapsedRealtime() + 10_000
            while (plans().getJSONObject(1).getString("status") != "本轮已停止") {
                check(SystemClock.elapsedRealtime() < deadline) { "Stop action did not cancel the running turn" }
                SystemClock.sleep(100)
            }
            release.countDown()
            check(lateResponse.await(5, TimeUnit.SECONDS)) { "Fixture did not attempt to send its late response" }
            check(history().toString() == beforeStop) { "Cancelled plan wrote history" }
            val saved = plans()
            check(saved.length() == 2)
            for ((index, due) in listOf(0 to first, 1 to second)) {
                val plan = saved.getJSONObject(index)
                check(plan.getBoolean("enabled") && plan.getLong("due") == due + 300) { "Schedule did not survive stop: $plan" }
            }
            open()
            await("Future plans did not resume monitoring on reopen") { notification() != null }
            SystemClock.sleep(2_000)
            check(history().toString() == beforeStop && plans().toString() == saved.toString()) { "Reopen replayed a plan" }
            fixtureError.get()?.let { throw it }
        } finally {
            release.countDown()
            runOnMainSync { home.stopAll() }
            server.close()
            worker.join(6_000)
            shell("input keyevent KEYCODE_WAKEUP")
        }
    }
}
