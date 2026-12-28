package com.blueorca.home

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import java.util.concurrent.TimeUnit

private val liveClient by lazy {
    OkHttpClient.Builder()
        .followRedirects(false)
        .followSslRedirects(false)
        .pingInterval(25, TimeUnit.SECONDS)
        .build()
}

internal suspend fun listenTown(base: String, token: String, social: Boolean, changed: () -> Unit) {
    val origin = base.trim().trimEnd('/')
    if (!origin.startsWith("https://") || token.isBlank()) return
    val stream = if (social) "social" else "game"
    val request = Request.Builder().url("$origin/api/v2/$stream/live").build()
    var retry = 1_000L
    while (currentCoroutineContext().isActive) {
        val closed = CompletableDeferred<Boolean>()
        val socket = liveClient.newWebSocket(request, object : WebSocketListener() {
            private var ready = false
            override fun onOpen(webSocket: WebSocket, response: Response) {
                if (!webSocket.send(token)) closed.complete(false)
            }
            override fun onMessage(webSocket: WebSocket, text: String) {
                if (text == "ready") ready = true
                if (ready && (text == "refresh" || text == "ready")) changed()
            }
            override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
                webSocket.close(1000, null)
                closed.complete(ready)
            }
            override fun onClosed(webSocket: WebSocket, code: Int, reason: String) {
                closed.complete(ready)
            }
            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                closed.complete(ready)
            }
        })
        val connected = try { closed.await() } finally { socket.cancel() }
        retry = if (connected) 1_000L else (retry * 2L).coerceAtMost(60_000L)
        delay(retry)
    }
}
