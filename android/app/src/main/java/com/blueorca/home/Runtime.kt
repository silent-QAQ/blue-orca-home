package com.blueorca.home

import com.blueorca.home.ffi.MobileBridge
import com.blueorca.home.ffi.CommandException
import com.blueorca.home.ffi.cancelTurn
import com.blueorca.home.ffi.runCommand
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONObject
import java.time.OffsetDateTime

internal val activeTurns = MutableStateFlow(0)
internal fun stopTurn(id: String) = cancelTurn(id)

internal suspend fun orcaCall(
    path: String,
    req: JSONObject,
    linux: Boolean = false,
    planStarted: (String) -> Boolean = { true },
    delta: (String, String) -> Unit = { _, _ -> },
): String =
    withContext(Dispatchers.IO) {
        val send = req.optString("op") in setOf("send", "avatar_design")
        val mayRequestApproval = send || req.optString("op") == "plan_tick"
        if (send) req.put("offset_seconds", OffsetDateTime.now().offset.totalSeconds)
        if (mayRequestApproval) activeTurns.update { it + 1 }
        val bridge = object : MobileBridge {
            override fun planStarted(turnId: String) = planStarted.invoke(turnId)
            override fun linuxRequest(request: String): String? =
                if (linux && req.optString("op") == "send") LinuxTools.request(request) else null
            override fun browserRequest(request: String): String? = OffscreenBrowser.request(request)
            override fun seal(context: ByteArray, plaintext: ByteArray) = ProviderKey(plaintext).seal(context)
            override fun unseal(context: ByteArray, envelope: ByteArray) = ProviderKey().decrypt(context, envelope)
            override fun delta(text: String, reasoning: String) { delta.invoke(text, reasoning) }
        }
        try {
            runCommand(path, req.toString(), bridge)
        } catch (e: CommandException.Failed) {
            throw IllegalStateException(e.reason)
        } finally {
            if (mayRequestApproval) activeTurns.update { it - 1 }
        }
    }
