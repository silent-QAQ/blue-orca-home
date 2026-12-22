package com.blueorca.home

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import java.text.DateFormat
import java.util.Date

private enum class MediaAction(val title: String, val op: String, val purpose: String = "") {
    Gallery("媒体库", "media_list"),
    Vision("识图", "media_vision", "vision"),
    Draw("绘图", "media_image", "image"),
    Speech("语音", "media_tts", "tts"),
    Search("搜索", "media_search"),
    Read("阅读", "media_read")
}

@Composable
private fun MediaChoices(options: List<Pair<String, String>>, selected: String, choose: (String) -> Unit) {
    var show by remember { mutableStateOf(false) }
    Box {
        OutlinedButton(onClick = { show = true }) {
            Text(options.firstOrNull { it.first == selected }?.second ?: "跟随模型绑定", maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        DropdownMenu(expanded = show, onDismissRequest = { show = false }) {
            for ((value, label) in options) DropdownMenuItem(text = { Text(label) }, onClick = {
                choose(value)
                show = false
            })
        }
    }
}

@Composable
internal fun MediaPage(path: String, back: () -> Unit) {
    BackHandler { back() }
    val scope = rememberCoroutineScope()
    var action by rememberSaveable { mutableStateOf(MediaAction.Gallery) }
    var busy by remember { mutableStateOf(false) }
    var issue by remember { mutableStateOf("") }
    var selected by rememberSaveable { mutableStateOf("") }
    var text by rememberSaveable(action) { mutableStateOf("") }
    var url by rememberSaveable { mutableStateOf("") }
    var voice by rememberSaveable { mutableStateOf("alloy") }
    var format by rememberSaveable { mutableStateOf("wav") }
    var size by rememberSaveable { mutableStateOf("1024x1024") }
    var count by rememberSaveable { mutableIntStateOf(8) }
    var maxChars by rememberSaveable { mutableIntStateOf(5000) }
    var model by rememberSaveable(action) { mutableStateOf("") }
    var models by remember { mutableStateOf(emptyList<Pair<String, String>>()) }
    var bindings by remember { mutableStateOf(JSONObject()) }
    var output by remember(action) { mutableStateOf<JSONObject?>(null) }
    var confirmRemote by remember { mutableStateOf(false) }
    var offset by rememberSaveable { mutableIntStateOf(0) }
    var revision by remember { mutableIntStateOf(0) }
    val scroll = rememberScrollState()
    LaunchedEffect(path) {
        try {
            val snapshot = mediaRequest(path, JSONObject().put("op", "snapshot"))
            bindings = snapshot.getJSONObject("bindings")
            val rows = snapshot.getJSONArray("models")
            models = List(rows.length()) { i ->
                val row = rows.getJSONObject(i)
                row.getString("id") to row.getString("name")
            }
        } catch (e: CancellationException) { throw e } catch (_: Exception) {
            issue = "模型列表暂不可用，可先浏览本地媒体。"
        }
    }
    LaunchedEffect(action, offset, revision) {
        scroll.scrollTo(0)
        if (action == MediaAction.Gallery) {
            try {
                output = mediaRequest(path, JSONObject().put("op", "media_list").put("offset", offset))
            } catch (e: CancellationException) { throw e } catch (e: Exception) {
                issue = e.message ?: "媒体库读取失败"
            }
        }
    }
    fun switch(next: MediaAction) {
        if (action != next) url = ""
        issue = ""
        action = next
    }
    fun runAction() {
        if (busy) return
        val current = action
        val req = JSONObject().put("op", current.op).put("confirmed", true)
        if (current.purpose.isNotEmpty()) {
            req.put("purpose", current.purpose)
            if (model.isNotEmpty()) req.put("model_id", model)
        }
        when (current) {
            MediaAction.Vision -> {
                req.put("text", text)
                if (url.isNotBlank()) req.put("url", url.trim()).put("allow_remote", true)
                else req.put("id", selected)
            }
            MediaAction.Draw -> req.put("text", text).put("size", size)
            MediaAction.Speech -> req.put("text", text).put("format", format).put("voice", voice)
            MediaAction.Read -> req.put("url", url.trim()).put("max_chars", maxChars.coerceIn(1, 12000))
            MediaAction.Search -> req.put("text", text).put("count", count.coerceIn(1, 10))
            MediaAction.Gallery -> return
        }
        busy = true
        issue = ""
        output = null
        scope.launch {
            try {
                val result = mediaRequest(path, req)
                if (result.has("id")) selected = result.getString("id")
                output = result
            } catch (e: CancellationException) { throw e } catch (e: Exception) {
                issue = e.message ?: "请求失败，请检查模型与网络设置"
            } finally { busy = false }
        }
    }
    if (confirmRemote) {
        AlertDialog(
            onDismissRequest = { confirmRemote = false },
            title = { Text("发送公网图片？") },
            text = { Text("将下载这张图片并发送给识图模型。图片会离开本机，无法撤回。\n\n${url.trim()}") },
            confirmButton = { TextButton(onClick = { confirmRemote = false; runAction() }) { Text("确认发送") } },
            dismissButton = { TextButton(onClick = { confirmRemote = false }) { Text("取消") } },
        )
    }
    Column(Modifier.fillMaxSize().safeDrawingPadding().imePadding().padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            SidebarButton()
            TextButton(onClick = back) { Text("返回") }
            Text("媒体与联网", Modifier.weight(1f), style = MaterialTheme.typography.titleLarge)
        }
        Text("在模型页配置连接和绑定；这里实际调用识图、绘图、语音、搜索与网页阅读。",
            color = chatMuted, style = MaterialTheme.typography.bodySmall)
        Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            for (next in MediaAction.entries) FilterChip(selected = next == action, enabled = !busy,
                onClick = { switch(next) }, label = { Text(next.title) })
        }
        if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        if (issue.isNotBlank()) Text(issue, color = MaterialTheme.colorScheme.error)
        Column(Modifier.weight(1f).verticalScroll(scroll).padding(bottom = 16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            if (action == MediaAction.Gallery || action == MediaAction.Vision) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    MediaPicker(path, { id ->
                        selected = id
                        url = ""
                        issue = ""
                        offset = 0
                        revision++
                    }, { issue = it })
                    Text("PNG、JPEG 或 WebP，单张最多 4 MiB", style = MaterialTheme.typography.bodySmall)
                }
            }
            if (action.purpose.isNotEmpty()) {
                val name = models.firstOrNull { it.first == bindings.optString(action.purpose) }?.second
                val label = if (name != null) "已绑定 · $name" else "自动选择${action.title}模型"
                MediaChoices(listOf("" to label) + models, model) { model = it }
            }
            if (action == MediaAction.Speech) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    OutlinedTextField(voice, { voice = it }, label = { Text("音色名称") }, modifier = Modifier.weight(1f), singleLine = true)
                    MediaChoices(listOf("wav", "mp3", "ogg").map { it to it.uppercase() }, format) { format = it }
                }
            }
            if (action == MediaAction.Draw) MediaChoices(listOf("1024x1024", "1024x1536", "1536x1024", "512x512", "auto").map { it to it }, size) { size = it }
            if (action == MediaAction.Vision || action == MediaAction.Read) {
                OutlinedTextField(url, { url = it }, label = { Text(if (action == MediaAction.Vision) "公网图片链接（留空使用选图）" else "网页链接") },
                    modifier = Modifier.fillMaxWidth(), singleLine = true)
            }
            if (selected.isNotEmpty() && (action == MediaAction.Gallery || action == MediaAction.Vision && url.isBlank() && selected.isImageId())) {
                MediaPreview(path, selected)
                if (action == MediaAction.Gallery && selected.isImageId()) TextButton(onClick = { switch(MediaAction.Vision) }) { Text("识别这张图") }
            }
            if (action != MediaAction.Gallery) {
                if (action != MediaAction.Read) {
                    val label = when (action) {
                        MediaAction.Speech -> "输入要朗读的文字"
                        MediaAction.Draw -> "描述想画的内容"
                        MediaAction.Search -> "搜索关键词"
                        else -> "想了解图中的什么？（可选）"
                    }
                    OutlinedTextField(text, { text = it }, label = { Text(label) }, modifier = Modifier.fillMaxWidth(), minLines = 2, maxLines = 5)
                }
                if (action == MediaAction.Search) {
                OutlinedTextField(count.toString(), { count = it.toIntOrNull()?.coerceIn(1, 10) ?: 8 }, label = { Text("搜索条数（1–10）") }, modifier = Modifier.fillMaxWidth(), singleLine = true)
                Text("关键词将发送到必应搜索。", style = MaterialTheme.typography.bodySmall)
            }
            if (action == MediaAction.Read) {
                OutlinedTextField(maxChars.toString(), { maxChars = it.toIntOrNull()?.coerceIn(1, 12000) ?: 5000 }, label = { Text("正文上限（1–12000 字）") }, modifier = Modifier.fillMaxWidth(), singleLine = true)
                Text("只提取静态正文，不执行脚本。", style = MaterialTheme.typography.bodySmall)
            }
            val remote = action == MediaAction.Vision && url.isNotBlank()
                val canRun = when (action) {
                    MediaAction.Vision -> remote || selected.isImageId()
                    MediaAction.Read -> url.isNotBlank()
                    else -> text.isNotBlank()
                }
                Button(onClick = { if (remote) confirmRemote = true else runAction() }, enabled = !busy && canRun, modifier = Modifier.fillMaxWidth()) {
                    Text(if (remote) "下载公网图片并发送给识图模型" else "开始${action.title}")
                }
            }
            output?.let { result ->
                if (result.has("id")) MediaPreview(path, result.getString("id"))
                if (result.has("text")) {
                    if (result.optString("title").isNotBlank()) Text(result.getString("title"), style = MaterialTheme.typography.titleMedium)
                    SelectionContainer { Text(result.getString("text")) }
                    if (result.optBoolean("truncated")) Text("正文超过读取上限，已截断。")
                }
                val rows = result.optJSONArray("items") ?: JSONArray()
                if (action == MediaAction.Search) {
                    if (rows.length() == 0) Text("没有搜索结果，请更换关键词。")
                    for (i in 0 until rows.length()) {
                        val item = rows.getJSONObject(i)
                        HorizontalDivider()
                        Text(item.getString("title"), style = MaterialTheme.typography.titleMedium)
                        SelectionContainer { Text(item.getString("url"), style = MaterialTheme.typography.bodySmall) }
                        Text(item.optString("snippet"))
                        TextButton(onClick = {
                            switch(MediaAction.Read)
                            url = item.getString("url")
                        }) { Text("查看链接") }
                    }
                }
                if (action == MediaAction.Gallery) {
                    val total = result.optInt("total")
                    Text(if (total == 0) "还没有媒体，从相册选一张图片吧。" else "本地媒体 · 共 $total 项")
                    for (i in 0 until rows.length()) {
                        val item = rows.getJSONObject(i)
                        val kind = when (item.getString("kind")) { "voice" -> "语音"; "generated" -> "绘图"; else -> "相册" }
                        val time = DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT).format(Date(item.getLong("time")))
                        OutlinedButton(onClick = {
                            selected = item.getString("id")
                            scope.launch { scroll.scrollTo(0) }
                        }, modifier = Modifier.fillMaxWidth()) {
                            Text("$kind · $time · ${(item.getLong("bytes") + 1023) / 1024} KiB")
                        }
                    }
                    if (total > 50) Row {
                        TextButton(enabled = offset > 0, onClick = { offset = (offset - 50).coerceAtLeast(0) }) { Text("上一页") }
                        TextButton(enabled = offset + 50 < total, onClick = { offset += 50 }) { Text("下一页") }
                    }
                }
            }
        }
    }
}

private fun String.isImageId() = startsWith("media/uploads/") || startsWith("media/imagegen/images/")
