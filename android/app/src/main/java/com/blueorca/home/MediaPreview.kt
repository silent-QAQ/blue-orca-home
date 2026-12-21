package com.blueorca.home

import android.content.ContentResolver
import android.graphics.BitmapFactory
import android.media.MediaPlayer
import android.net.Uri
import android.util.Base64
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts.PickVisualMedia
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.File

private const val IMAGE_LIMIT = 4 * 1024 * 1024
private val previewSlots = Semaphore(2)

internal suspend fun mediaRequest(path: String, req: JSONObject): JSONObject {
    return JSONObject(orcaCall(path, req))
}

private fun importRequest(resolver: ContentResolver, uri: Uri): JSONObject {
    require(uri.scheme == ContentResolver.SCHEME_CONTENT) { "请选择系统相册中的图片" }
    val out = ByteArrayOutputStream()
    val buffer = ByteArray(32 * 1024)
    val source = resolver.openInputStream(uri) ?: error("无法打开这张图片")
    source.use {
        while (true) {
            val n = it.read(buffer)
            if (n < 0) break
            require(out.size() + n <= IMAGE_LIMIT) { "单张图片不能超过 4 MiB" }
            out.write(buffer, 0, n)
        }
    }
    return JSONObject().put("op", "media_import")
        .put("mime", resolver.getType(uri).orEmpty())
        .put("data", Base64.encodeToString(out.toByteArray(), Base64.NO_WRAP))
}

@Composable
internal fun MediaPicker(path: String, onPick: (String) -> Unit, onError: (String) -> Unit, sessionId: String = "local") {
    val resolver = LocalContext.current.contentResolver
    val scope = rememberCoroutineScope()
    var loading by remember { mutableStateOf(false) }
    val success by rememberUpdatedState(onPick)
    val failure by rememberUpdatedState(onError)
    val launcher = rememberLauncherForActivityResult(PickVisualMedia()) { uri ->
        if (uri != null && !loading) scope.launch {
            loading = true
            try {
                val request = withContext(Dispatchers.IO) {
                    try {
                        importRequest(resolver, uri).put("session", sessionId)
                    } catch (e: IllegalArgumentException) {
                        throw e
                    } catch (_: Exception) {
                        error("图片无法打开，请重新选择")
                    }
                }
                val id = mediaRequest(path, request).getString("id")
                success(id)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                failure(e.message ?: "图片导入失败，请重新选择")
            } finally {
                loading = false
            }
        }
    }
    OutlinedButton(enabled = !loading, onClick = {
        try {
            launcher.launch(PickVisualMediaRequest(PickVisualMedia.ImageOnly))
        } catch (_: Exception) {
            failure("无法打开系统照片选择器")
        }
    }) { Text(if (loading) "导入中…" else "选图") }
}

private fun preview(file: File): ImageBitmap {
    val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeFile(file.path, options)
    require(options.outWidth > 0 && options.outHeight > 0) { "图片无法解析" }
    options.inSampleSize = 1
    while (maxOf(options.outWidth, options.outHeight) / options.inSampleSize > 1440) {
        options.inSampleSize *= 2
    }
    options.inJustDecodeBounds = false
    return BitmapFactory.decodeFile(file.path, options)?.asImageBitmap() ?: error("图片解码失败")
}

@Composable
internal fun MediaPreview(path: String, id: String) {
    var bitmap by remember(path, id) { mutableStateOf<ImageBitmap?>(null) }
    var voice by remember(path, id) { mutableStateOf<File?>(null) }
    var errorText by remember(path, id) { mutableStateOf("") }
    var expanded by remember(path, id) { mutableStateOf(false) }
    LaunchedEffect(path, id) {
        try {
            previewSlots.withPermit {
                val data = mediaRequest(path, JSONObject().put("op", "media_open").put("id", id))
                val file = File(path, data.getString("id"))
                if (data.getString("mime").startsWith("audio/")) voice = file
                else bitmap = withContext(Dispatchers.IO) { preview(file) }
            }
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            errorText = "媒体已失效或无法打开"
        }
    }
    val image = bitmap
    val audio = voice
    when {
        image != null -> {
            Image(image, "轻触放大图片", Modifier.fillMaxWidth().heightIn(max = 260.dp).clickable { expanded = true })
            if (expanded) Dialog(onDismissRequest = { expanded = false }) {
                Image(image, "轻触关闭大图", Modifier.fillMaxWidth().clickable { expanded = false })
            }
        }
        audio != null -> MediaVoice(audio)
        errorText.isNotEmpty() -> Text(errorText, color = MaterialTheme.colorScheme.error)
        else -> LinearProgressIndicator(Modifier.fillMaxWidth())
    }
}

@Composable
private fun MediaVoice(file: File) {
    var player by remember(file) { mutableStateOf<MediaPlayer?>(null) }
    var failure by remember(file) { mutableStateOf(false) }
    fun release() {
        val old = player
        player = null
        old?.release()
    }
    DisposableEffect(file) { onDispose { release() } }
    OutlinedButton(onClick = {
        if (player != null) {
            release()
        } else {
            failure = false
            try {
                val current = MediaPlayer()
                player = current
                current.setOnCompletionListener { if (player === it) release() }
                current.setOnErrorListener { failed, _, _ ->
                    if (player === failed) {
                        failure = true
                        release()
                    }
                    true
                }
                current.setOnPreparedListener {
                    if (player === it) try { it.start() } catch (_: Exception) {
                        failure = true
                        release()
                    }
                }
                current.setDataSource(file.absolutePath)
                current.prepareAsync()
            } catch (_: Exception) {
                release()
                failure = true
            }
        }
    }) { Text(if (player == null) "播放语音" else "停止播放") }
    if (failure) Text("播放失败，请检查音频格式或重新合成", color = MaterialTheme.colorScheme.error)
}
