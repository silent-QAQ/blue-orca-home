package com.blueorca.home

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CancellationException
import org.json.JSONException
import java.io.IOException

internal class SnowLumaConsole {
    private var client: SnowLumaClient? = null
    var page by mutableStateOf<SnowPage>(SnowPage.Login())
        private set
    var port by mutableStateOf("5099")
        private set
    var busy by mutableStateOf(false)
        private set
    var error by mutableStateOf<String?>(null)
        private set
    var notice by mutableStateOf<String?>(null)
        private set
    var logs by mutableStateOf<List<String>?>(null)
        private set

    fun editPort(input: String) {
        if (busy || client != null || input.length > 5 || !input.all { it in '0'..'9' }) return
        port = input
        page = SnowPage.Login()
        error = null
    }

    suspend fun login(password: String, totp: String) = perform {
        val number = port.toIntOrNull()?.takeIf { it in 1..65535 } ?: throw SnowFailure(0, "请输入有效端口")
        val session = SnowLumaClient(number).login(password, totp)
        if (session == null) {
            page = SnowPage.Login(needsTotp = true)
        } else {
            client = session
            page = SnowPage.Retry
            page = session.load()
        }
    }

    suspend fun accept() = perform {
        val consent = page as? SnowPage.Consent ?: return@perform
        val session = client ?: return@perform
        session.consent(consent.version)
        page = SnowPage.Retry
        page = session.load()
    }

    suspend fun changePassword(old: String, new: String) = perform {
        val session = client ?: return@perform
        try {
            session.changePassword(old, new)
        } catch (e: SnowFailure) {
            // Both an incorrect current password and an expired session return HTTP 401.
            if (e.code != 401) throw e
            page = SnowPage.Retry
            page = session.load()
            error = e.message
            return@perform
        }
        clear()
        notice = "密码已修改，请用新密码重新登录。"
    }

    suspend fun logout() = perform {
        val session = client ?: return@perform
        clear()
        try {
            session.logout()
        } catch (e: IOException) {
            if (e !is SnowFailure || e.code != 401) throw SnowFailure(0, "已清除本机登录，服务端注销未确认。")
        }
    }

    fun hideLogs() { logs = null }

    suspend fun refresh(showLogs: Boolean = logs != null) = perform {
        val session = client ?: return@perform
        page = if (page is SnowPage.Overview) session.overview() else session.load()
        if (showLogs && page is SnowPage.Overview) {
            try {
                logs = session.logs()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                logs = null
                if (e is SnowFailure && e.code in setOf(401, 403)) throw e
                error = "日志读取失败，请稍后重试。"
            }
        }
    }

    private fun clear() {
        client = null
        logs = null
        page = SnowPage.Login()
    }

    private suspend fun perform(action: suspend () -> Unit) {
        if (busy) return
        busy = true
        error = null
        notice = null
        try {
            action()
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            val expired = client != null && e is SnowFailure && e.code == 401
            if (expired) clear()
            else if (page is SnowPage.Overview || (e is SnowFailure && e.code in setOf(403, 409))) {
                if (client != null) page = SnowPage.Retry
                logs = null
            }
            error = when {
                expired -> "登录已过期，请重新登录。"
                e is SnowFailure -> e.message
                e is JSONException -> "管理服务返回了无法识别的数据，请核对端口和版本。"
                e is IOException -> "无法连接本机端口 $port，请确认 SnowLuma 已启动。"
                else -> "读取管理服务失败。"
            }
        } finally {
            busy = false
        }
    }
}
