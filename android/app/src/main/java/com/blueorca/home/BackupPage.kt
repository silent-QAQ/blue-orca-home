package com.blueorca.home

import android.content.ContentResolver
import android.net.Uri
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import java.io.File
import java.io.IOException
import java.nio.file.Files
import java.nio.file.LinkOption
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.json.JSONObject

private const val transferLimit = 128L * 1024 * 1024
private val transferLock = Mutex()
private val legacyDirectory = Regex("config|memory|memory/personas|memory/sessions(?:/[A-Za-z0-9_.-]+(?:/episodes|/knowledge)?)?|memory/uploads(?:/[A-Za-z0-9_-]+)?|plugins(?:/(?:tts(?:/data(?:/voice)?)?|image-gen(?:/data(?:/images)?)?))?")
private val legacyFile = Regex("config/config\\.json|memory/(?:index\\.json|facts\\.md|personas/[A-Za-z0-9_.-]+\\.md|sessions/[A-Za-z0-9_.-]+/(?:episodes/[A-Za-z0-9_.-]+\\.jsonl|knowledge/state\\.json)|uploads/[A-Za-z0-9_-]+/[A-Za-z0-9_-]+\\.(?:png|jpg|jpeg|webp))|plugins/(?:tts/data/voice/[A-Za-z0-9_-]+\\.(?:wav|mp3|ogg)|image-gen/data/images/[A-Za-z0-9_-]+\\.(?:png|jpg|jpeg|webp))")

private fun ContentResolver.copyDocument(uri: Uri, file: File, remaining: Long): Long {
    require(uri.scheme == ContentResolver.SCHEME_CONTENT)
    var total = 0L
    if (!file.createNewFile()) throw IOException()
    (openInputStream(uri) ?: throw IOException()).use { input ->
        file.outputStream().use { output ->
            val bytes = ByteArray(65536)
            while (true) {
                val size = input.read(bytes)
                if (size < 0) break
                total += size
                if (total > remaining) throw IOException()
                output.write(bytes, 0, size)
            }
            output.fd.sync()
        }
    }
    return total
}

// SAF display names are untrusted. Visit only documented folders and copy only
// recognized data files into the newly created private staging directory.
private fun ContentResolver.stageLegacy(tree: Uri, root: File) {
    require(tree.scheme == ContentResolver.SCHEME_CONTENT)
    var remaining = transferLimit
    var visited = 0
    val columns = arrayOf(Document.COLUMN_DOCUMENT_ID, Document.COLUMN_DISPLAY_NAME, Document.COLUMN_MIME_TYPE)
    fun visit(parent: String, prefix: String) {
        val children = DocumentsContract.buildChildDocumentsUriUsingTree(tree, parent)
        (query(children, columns, null, null, null) ?: throw IOException()).use { cursor ->
            while (cursor.moveToNext()) {
                if (++visited > 20000) throw IOException()
                val id = cursor.getString(0) ?: continue
                val name = cursor.getString(1) ?: continue
                if (name.isBlank() || name.startsWith('.') || name.length > 160 || '/' in name || '\\' in name) continue
                val relative = prefix + name
                val file = File(root, relative)
                if (cursor.getString(2) == Document.MIME_TYPE_DIR && legacyDirectory.matches(relative)) {
                    if (!file.mkdir()) throw IOException()
                    visit(id, "$relative/")
                } else if (legacyFile.matches(relative)) {
                    val source = DocumentsContract.buildDocumentUriUsingTree(tree, id)
                    remaining -= copyDocument(source, file, remaining)
                }
            }
        }
    }
    visit(DocumentsContract.getTreeDocumentId(tree), "")
}

private fun removeStaging(file: File) {
    if (Files.isDirectory(file.toPath(), LinkOption.NOFOLLOW_LINKS)) {
        file.listFiles()?.forEach(::removeStaging)
    }
    Files.deleteIfExists(file.toPath())
}

private fun report(result: JSONObject): String = buildString {
    append("模型 ${result.optInt("models")} · 人格 ${result.optInt("personas")} · 会话 ${result.optInt("sessions")}\n")
    append("消息 ${result.optInt("messages")} · 事实 ${result.optInt("facts")} · 日记 ${result.optInt("diaries")} · 媒体 ${result.optInt("media")}")
    if (result.has("expired_voice")) append("\n已过期的语音引用 ${result.optInt("expired_voice")} 条，已替换为文字提示。")
    if (result.has("missing_count")) {
        append("\n媒体缺失 ${result.optInt("missing_count")}，不安全引用 ${result.optInt("rejected")}")
        result.optJSONArray("missing")?.let { missing ->
            for (i in 0 until missing.length()) append("\n${missing.optString(i)}")
        }
    }
}

@Composable
internal fun BackupPage(path: String, back: () -> Unit, onDataChanged: () -> Unit = {}) {
    val resolver = LocalContext.current.contentResolver
    val scope = rememberCoroutineScope()
    var pending by remember { mutableStateOf<Pair<String, Uri?>?>(null) }
    var busy by remember { mutableStateOf(false) }
    var message by remember { mutableStateOf("") }
    var failed by remember { mutableStateOf(false) }
    var withPreferences by remember { mutableStateOf(false) }
    var refreshPreferences by remember { mutableIntStateOf(0) }
    fun run(op: String, uri: Uri?) {
        if (busy) return
        if (op != "backup_export" && activeTurns.value > 0) {
            failed = true
            message = "请先结束正在进行的对话。"
            return
        }
        busy = true
        message = ""
        failed = false
        scope.launch {
            try {
                val result = withContext(Dispatchers.IO) {
                    transferLock.withLock {
                        val stage = when (op) {
                            "backup_export" -> File(path, "backup-export.json")
                            "backup_restore" -> File(path, "backup-import.json")
                            "backup_legacy" -> File(path, "legacy-import")
                            else -> null
                        }
                        if (op != "backup_export" && activeTurns.value > 0) throw IOException()
                        if (op == "backup_legacy") {
                            if (!requireNotNull(stage).mkdir()) throw IOException()
                        } else if (stage != null) {
                            Files.deleteIfExists(stage.toPath())
                        }
                        try {
                            when (op) {
                                "backup_legacy" -> resolver.stageLegacy(requireNotNull(uri), requireNotNull(stage))
                                "backup_restore" -> resolver.copyDocument(requireNotNull(uri), requireNotNull(stage), transferLimit)
                            }
                            val result = JSONObject(orcaCall(path, JSONObject().put("op", op).put("confirm", true)
                                .put("include_plugin_settings", op == "backup_export" && withPreferences)))
                            if (op == "backup_export") {
                                val destination = requireNotNull(uri)
                                require(destination.scheme == ContentResolver.SCHEME_CONTENT)
                                (resolver.openOutputStream(destination, "wt") ?: throw IOException()).use { output ->
                                    requireNotNull(stage).inputStream().use { input -> input.copyTo(output, 65536) }
                                }
                            }
                            result
                        } finally {
                            if (stage != null) runCatching { removeStaging(stage) }
                        }
                    }
                }
                refreshPreferences++
                if (op != "backup_export") onDataChanged()
                message = when (op) {
                    "backup_export" -> "已导出备份\n"
                    "backup_legacy" -> "已追加旧版数据。请核对并启用新连接。\n"
                    else -> "恢复完成。请重新设置密钥、启用连接并核对权限。\n"
                } + report(result)
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                failed = true
                message = when (op) {
                    "backup_export" -> "导出失败，请检查媒体是否完整、目标可写及存储空间。"
                    "backup_legacy" -> "导入失败，请检查目录结构、文件大小和记录 ID 冲突。原有数据未替换。"
                    "backup_rollback" -> "未找到可用快照，或快照恢复失败。"
                    else -> "恢复失败，请检查备份格式、大小、媒体引用和存储空间。"
                }
            } finally { busy = false }
        }
    }
    val create = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/json")) { uri ->
        if (uri != null) run("backup_export", uri)
    }
    val open = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) pending = "backup_restore" to uri
    }
    val tree = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        if (uri != null) pending = "backup_legacy" to uri
    }
    BackHandler { if (!busy) back() }
    Column(Modifier.fillMaxSize().background(Color(0xFFF2F9FA)).safeDrawingPadding().padding(horizontal = 16.dp),
        horizontalAlignment = Alignment.CenterHorizontally) {
        Row(Modifier.widthIn(max = 560.dp).fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            SidebarButton()
            TextButton(onClick = back, enabled = !busy) { Text("返回") }
            Text("备份与迁移", style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
        }
        if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        Column(Modifier.widthIn(max = 560.dp).fillMaxWidth().verticalScroll(rememberScrollState()).padding(vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)) {
            if (message.isNotEmpty()) Text(message, color = if (failed) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary)
            Text("备份含明文对话、记忆、QQ 记忆名单、模型参数和媒体。主人资料设置、密钥、授权和待重发内容不导出。上限 128 MiB。")
            Text("恢复时只保留两边都允许记忆的 QQ。名单无交集或旧备份缺少规则时，将暂停 QQ 记忆，可在「主人与人物记忆」中调整。")
            Row(verticalAlignment = Alignment.CenterVertically) {
                Checkbox(checked = withPreferences, onCheckedChange = { withPreferences = it }, enabled = !busy)
                Text("额外导出已安装插件的文本设置")
            }
            if (withPreferences) Text("文本设置将以明文保存。请先确认其中没有令牌或其他隐私。插件代码、独立存储和授权均不导出。")
            Button({ create.launch("blue-orca-home.json") }, Modifier.fillMaxWidth(), enabled = !busy) { Text("导出 JSON 备份") }
            ImportedPreferences(path, refreshPreferences, !busy)
            OutlinedButton({ open.launch(arrayOf("*/*")) }, Modifier.fillMaxWidth(), enabled = !busy) { Text("从备份恢复") }
            HorizontalDivider()
            Text("选择旧版数据根目录，内含 config 或 memory。仅追加旧版记录，遇到 ID 冲突时取消导入。不会运行旧插件。")
            OutlinedButton({ tree.launch(null) }, Modifier.fillMaxWidth(), enabled = !busy) { Text("导入旧版目录") }
            HorizontalDivider()
            Text("每次恢复或导入前保留一份本机快照。快照不含密钥和授权。已有媒体不会被删除。")
            TextButton({ pending = "backup_rollback" to null }, Modifier.fillMaxWidth(), enabled = !busy) { Text("恢复上一次操作前的快照") }
        }
    }
    pending?.let { (op, uri) ->
        val legacy = op == "backup_legacy"
        AlertDialog(onDismissRequest = { pending = null },
            title = { Text(if (legacy) "追加旧版数据？" else "替换本机数据？") },
            text = { Text(if (legacy) "将只读导入配置、记忆及引用的图片和语音。请确认所选目录可信。"
                else "当前连接及其密钥、模型、人格、会话和记忆将被替换，运行授权将清除。恢复后须重新配置密钥。请先停止对话，并确认备份来源可信。") },
            dismissButton = { TextButton({ pending = null }) { Text("取消") } },
            confirmButton = { TextButton({ pending = null; run(op, uri) }) { Text(if (legacy) "确认导入" else "确认恢复") } })
    }
}
