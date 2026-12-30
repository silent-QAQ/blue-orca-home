package com.blueorca.home

import androidx.compose.runtime.*
import com.blueorca.home.ffi.ConnectionInfo
import com.blueorca.home.ffi.listConnections
import kotlinx.coroutines.*
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import java.util.UUID

internal fun chatRequest(op: String, vararg args: Pair<String, Any?>) = JSONObject().apply {
    put("op", op)
    for ((key, value) in args) if (value != null) put(key, value)
}

internal fun JSONObject.flag(key: String) = optBoolean(key) || optInt(key) == 1
internal fun JSONObject.string(key: String) = if (isNull(key)) "" else optString(key)
internal fun <T> JSONArray.rows(convert: (JSONObject) -> T) = List(length()) { convert(getJSONObject(it)) }

internal fun chatError(e: Exception): String = when (e) {
    is CancellationException -> throw e
    is JSONException -> "本机核心返回了无法识别的内容，请刷新。"
    else -> e.message?.takeIf { it.isNotBlank() } ?: "操作未完成，请重试。"
}

internal data class ChatModel(
    val id: String, val provider: String, val name: String,
    val profileRevision: Long = 0, val contextTokens: Int? = null,
    val thinking: Boolean? = null, val effort: String = "",
)
internal data class ChatPersona(val id: String, val name: String, val prompt: String)
internal data class ChatSession(val id: String, val title: String, val persona: String, val isolated: Boolean)
internal data class ChatLine(
    val seq: Long, val role: String, val text: String, val reasoning: String, val turnId: String = "",
)
internal fun chatLines(raw: String) = JSONArray(raw).rows {
    ChatLine(it.getLong("seq"), it.getString("role"), it.string("text"), it.string("reasoning"), it.string("turn_id"))
}

// Only show known operation labels and receipt status. Never render arguments or raw results.
private fun summarizeTools(records: List<JSONObject>): String = records.groupingBy { record ->
    val action = when (record.string("name")) {
        "remember_fact" -> "保存记忆"
        "edit_facts" -> "更新会话事实"
        "inspect_execution" -> "查看执行记录"
        "voice_say" -> "语音合成"
        "recall_memory" -> "检索记忆"
        "web_search" -> "搜索网页"
        "read_webpage" -> "阅读网页"
        "recognize_remote_image" -> "识别公网图片"
        else -> record.string("name").takeIf { it.startsWith("linux_") }?.let { "Linux · " + it.removePrefix("linux_") } ?: "扩展工具"
    }
    val status = when (record.opt("ok")) {
        true -> "成功"
        false -> "未成功"
        else -> "结果未知"
    }
    val reason = if (record.string("name") == "voice_say" && record.opt("ok") == false) {
            record.optString("reason").take(120)
        } else ""
        if (reason.isBlank()) "$action$status" else "$action$status：$reason"
}.eachCount().entries.joinToString(" · ") { (label, count) ->
    if (count == 1) label else "$label × $count"
}

internal class ChatSnapshot(private val json: JSONObject, val providers: List<ConnectionInfo>) {
    val models = json.getJSONArray("models").rows {
        val profile = it.optJSONObject("profile")
        ChatModel(it.getString("id"), it.getString("provider_id"), it.getString("name"),
            it.optLong("profile_revision"), (profile?.opt("context_tokens") as? Number)?.toInt(),
            profile?.opt("thinking") as? Boolean, profile?.string("reasoning_effort").orEmpty())
    }
    private val bindings = json.getJSONObject("bindings")
    fun route(purpose: String): List<String> {
        val ids = json.optJSONObject("routes")?.optJSONArray(purpose) ?: return listOfNotNull(bound(purpose)?.id)
        return List(ids.length()) { ids.getString(it) }
    }
    fun configured(purpose: String) = json.optJSONObject("configured")?.optBoolean(purpose) == true
    fun bound(purpose: String) = models.find { it.id == bindings.string(purpose) }
    // Match the core: only fall back when exactly one model is usable.
    fun selectedModel(purpose: String) = bound(purpose) ?: models.singleOrNull()?.takeUnless { configured(purpose) }
    fun providerName(id: String) = providers.find { it.id == id }?.name ?: "连接不可用"
    val personas = json.getJSONArray("personas").rows {
        ChatPersona(it.getString("id"), it.getString("name"), it.string("prompt"))
    }
    private fun sessions(key: String) = (json.optJSONArray(key) ?: JSONArray()).rows {
        ChatSession(it.getString("id"), it.getString("title"), it.string("persona_id"), it.flag("isolated"))
    }
    val sessions = sessions("sessions")
    val agents = sessions("agents")
    val designs = sessions("designs")
    val trash = sessions("trash")
}

internal class ChatStore(val path: String, private val scope: CoroutineScope) {
    var snapshot by mutableStateOf<ChatSnapshot?>(null)
        private set
    var busy by mutableStateOf(false)
        private set
    var error by mutableStateOf<String?>(null)

    // Only one editor operation at a time. Failed writes leave the form intact.
    fun run(action: suspend () -> Unit) {
        if (busy) return
        busy = true
        error = null
        scope.launch {
            try { action() }
            catch (e: Exception) { error = chatError(e) }
            finally { busy = false }
        }
    }

    suspend fun reload() {
        val raw = orcaCall(path, chatRequest("snapshot"))
        snapshot = withContext(Dispatchers.IO) {
            val connections = try { listConnections(path) }
            catch (e: CancellationException) { throw e }
            catch (_: Exception) { throw Exception("无法读取模型连接，请刷新。") }
            ChatSnapshot(JSONObject(raw), connections)
        }
    }

    fun save(request: JSONObject, done: (String) -> Unit) = run {
        val result = orcaCall(path, request)
        reload()
        done(result)
    }
}

// The callback can run on a native thread. Only the UI coroutine writes Compose state.
private class ChatBuffer {
    private val body = StringBuilder()
    private val thoughts = StringBuilder()
    private var dirty = false

    @Synchronized fun add(text: String, reasoning: String) {
        if (text == "\u001e") {
            body.clear()
            thoughts.clear()
        } else appendPreview(body, text)
        appendPreview(thoughts, reasoning)
        dirty = true
    }

    private fun appendPreview(target: StringBuilder, chunk: String) {
        val room = 128 * 1024 - target.length
        if (room <= 0) return
        if (chunk.length <= room) target.append(chunk)
        else {
            var end = room
            if (chunk[end - 1].isHighSurrogate()) end--
            target.append(chunk, 0, end).append("…（仅预览，完成后显示全文）")
        }
    }

    @Synchronized fun take(): Pair<String, String>? {
        if (!dirty) return null
        dirty = false
        return body.toString() to thoughts.toString()
    }
}

internal class ChatThread(
    val path: String, val sessionId: String, private val scope: CoroutineScope,
    private val onTurn: (Boolean) -> Unit,
    private val avatarActions: () -> List<String> = { emptyList() },
    private val onAvatarAction: (String) -> Unit = {},
    private val onReply: (String) -> Unit = {},
) {
    val isAgent = sessionId.startsWith("agent:")
    var images by mutableStateOf(emptyList<String>())
    private val pageSize = 40
    var history by mutableStateOf(emptyList<ChatLine>())
    var toolSummaries by mutableStateOf(emptyMap<String, String>())
        private set
    var rejectedSpeech: Pair<String, String>? = null
        private set
    var diaryWarning by mutableStateOf(false)
    val openThoughts = mutableStateMapOf<String, Boolean>()
    var loading by mutableStateOf(false)
    var ready by mutableStateOf(false)
    var older by mutableStateOf(false)
    var draft by mutableStateOf("")
    var error by mutableStateOf<String?>(null)
    var pending by mutableStateOf("")
    var answer by mutableStateOf("")
    var thinking by mutableStateOf("")
    var stopping by mutableStateOf(false)
    var appending by mutableStateOf(false)
    var turn by mutableStateOf<String?>(null)
        private set

    private suspend fun fetch(before: Long?): List<ChatLine> {
        val raw = orcaCall(path, chatRequest("history", "session_id" to sessionId,
            "before" to before, "limit" to pageSize))
        return withContext(Dispatchers.Default) { chatLines(raw) }
    }

    private suspend fun refreshToolSummaries() {
        try {
            val raw = orcaCall(path, chatRequest("tool_history", "session_id" to sessionId))
            toolSummaries = withContext(Dispatchers.Default) {
                JSONArray(raw).rows { it }.filter { it.string("turn_id").isNotBlank() }
                    .groupBy { it.string("turn_id") }.mapValues { summarizeTools(it.value) }
            }
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            // Optional receipts must not prevent loading committed messages.
        }
    }

    fun load(more: Boolean = false) {
        if (loading || turn != null) return
        loading = true
        error = null
        scope.launch {
            try {
                val page = fetch(if (more) history.firstOrNull()?.seq else null)
                older = (page.firstOrNull()?.seq ?: 0L) > 1L
                history = if (more) page + history else page
                ready = true
                if (!more && page.isNotEmpty()) refreshToolSummaries()
            } catch (e: Exception) { error = chatError(e) }
            finally { loading = false }
        }
    }

    fun stop() {
        val id = turn ?: return
        if (stopping) return
        stopping = true
        // The first cancellation can reach the native queue before send registers its ticket.
        scope.launch {
            try {
                while (turn == id) {
                    withContext(Dispatchers.IO) { stopTurn(id) }
                    delay(150)
                }
            } catch (e: Exception) {
                if (turn == id) {
                    stopping = false
                    error = chatError(e)
                }
            }
        }
    }

    fun submit() {
        val message = draft.trim()
        if (message.isEmpty() || appending || stopping || loading || !ready) return
        error = null
        val active = turn
        if (active != null) {
            appending = true
            scope.launch {
                try {
                    orcaCall(path, chatRequest("append", "turn_id" to active, "text" to message))
                    if (turn == active) {
                        pending += "\n\n$message"
                        draft = ""
                    } else if (draft.trim() == message) draft = ""
                } catch (e: Exception) { error = chatError(e) }
                finally { appending = false }
            }
            return
        }
        val id = UUID.randomUUID().toString()
        val attachments = images
        turn = id
        pending = message
        draft = ""
        answer = ""
        thinking = ""
        onTurn(true)
        scope.launch {
            val buffer = ChatBuffer()
            val ticker = launch {
                while (isActive) {
                    delay(40)
                    buffer.take()?.let { (text, reasoning) -> answer = text; thinking = reasoning }
                }
            }
            try {
                val raw = orcaCall(path, chatRequest("send", "session_id" to sessionId,
                    "turn_id" to id, "text" to message, "images" to JSONArray(attachments),
                    "avatar_actions" to JSONArray(avatarActions())), linux = true, delta = buffer::add)
                images = emptyList()
                ticker.cancel()
                val result = JSONObject(raw)
                answer = result.string("content")
                thinking = result.string("reasoning")
                onReply(answer)
                result.string("avatar_action").takeIf { it in avatarActions() }?.let(onAvatarAction)
                if (result.string("diary_warning").isNotBlank()) diaryWarning = true
                result.optJSONArray("tools")?.let { records ->
                    val tools = (0 until records.length()).mapNotNull { records.optJSONObject(it) }
                    rejectedSpeech = tools.firstOrNull { it.string("name") == "voice_say" && !it.flag("ok") }
                        ?.let { id to it.string("reason").ifBlank { "本轮语音合成未完成。" } }
                    val summary = summarizeTools(tools)
                    if (summary.isNotEmpty()) {
                        toolSummaries = mapOf(id to summary) + toolSummaries.entries.take(99).associate { it.toPair() }
                    }
                }
                // Reconcile against committed rows, preserving older pages already on screen.
                try {
                    val page = fetch(null)
                    val first = page.firstOrNull()?.seq ?: throw Exception("未读到新消息")
                    val previous = history.takeWhile { it.seq < first }
                    if (previous.isEmpty()) older = (page.firstOrNull()?.seq ?: 0L) > 1L
                    history = previous + page
                } catch (e: Exception) {
                    if (e is CancellationException) throw e
                    ready = false
                    error = "回复已生成，历史记录未能同步，请重新读取。"
                }
            } catch (e: Exception) {
                if (e is CancellationException) throw e
                openThoughts.remove("turn:$id")
                error = if (stopping) "本轮已停止，消息已放回输入框。" else chatError(e)
                draft = listOf(pending, draft).filter { it.isNotBlank() }.joinToString("\n\n")
            } finally {
                ticker.cancel()
                turn = null
                pending = ""
                answer = ""
                thinking = ""
                stopping = false
                onTurn(false)
            }
        }
    }
}
