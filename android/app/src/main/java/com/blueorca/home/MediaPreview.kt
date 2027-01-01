package com.blueorca.home

import android.content.ContentResolver
import android.graphics.BitmapFactory
import android.graphics.ImageDecoder
import android.graphics.drawable.AnimatedImageDrawable
import android.os.Build
import android.widget.ImageView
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
import androidx.compose.ui.viewinterop.AndroidView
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

private fun preview(file: File, limit: Int): android.graphics.Bitmap {
    val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeFile(file.path, options)
    require(options.outWidth > 0 && options.outHeight > 0) { "图片无法解析" }
    options.inSampleSize = 1
    while (maxOf(options.outWidth, options.outHeight) / options.inSampleSize > limit) {
        options.inSampleSize *= 2
    }
    options.inJustDecodeBounds = false
    return BitmapFactory.decodeFile(file.path, options) ?: error("图片解码失败")
}

@Composable
internal fun MediaPreview(path: String, id: String) {
    var source by remember(path, id) { mutableStateOf<File?>(null) }
    var bitmap by remember(path, id) { mutableStateOf<ImageBitmap?>(null) }
    var voice by remember(path, id) { mutableStateOf<File?>(null) }
    var gif by remember(path, id) { mutableStateOf<File?>(null) }
    var errorText by remember(path, id) { mutableStateOf("") }
    var expanded by remember(path, id) { mutableStateOf(false) }
    LaunchedEffect(path, id) {
        try {
            previewSlots.withPermit {
                val data = mediaRequest(path, JSONObject().put("op", "media_open").put("id", id))
                val file = File(path, data.getString("id"))
                val mime = data.getString("mime")
                if (mime.startsWith("audio/")) voice = file
                else {
                    source = file
                    bitmap = withContext(Dispatchers.IO) {
                        val size = Performance.current.thumbnail
                        Performance.thumbnail("${file.path}:${file.lastModified()}:${file.length()}:$size") {
                            preview(file, size)
                        }.asImageBitmap()
                    }
                    if (mime == "image/gif") gif = file
                }
            }
        } catch (e: CancellationException) {
            throw e
        } catch (_: OutOfMemoryError) {
            Performance.trim(true)
            errorText = "内存不足，暂时无法预览"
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
                Surface {
                    Column(Modifier.padding(12.dp)) {
                        val modifier = Modifier.fillMaxWidth().heightIn(max = 400.dp).weight(1f, fill = false)
                        val animation = gif
                        if (animation != null && Build.VERSION.SDK_INT >= 28) {
                            GifPreview(animation, image, modifier) { expanded = false }
                        } else {
                            val detail by produceState(image, source, image) {
                                try {
                                    value = previewSlots.withPermit {
                                        withContext(Dispatchers.IO) { preview(requireNotNull(source), 1440).asImageBitmap() }
                                    }
                                } catch (e: CancellationException) { throw e }
                                catch (_: Exception) { /* Keep the thumbnail. */ }
                                catch (_: OutOfMemoryError) { Performance.trim(true) }
                            }
                            Image(detail, "轻触关闭大图", modifier.clickable { expanded = false })
                        }
                        StickerControl(path, id)
                    }
                }
            }
        }
        audio != null -> MediaVoice(audio)
        errorText.isNotEmpty() -> Text(errorText, color = MaterialTheme.colorScheme.error)
        else -> LinearProgressIndicator(Modifier.fillMaxWidth())
    }
}

@androidx.annotation.RequiresApi(28)
@Composable
private fun GifPreview(file: File, firstFrame: ImageBitmap, modifier: Modifier, close: () -> Unit) {
    var animation by remember(file) { mutableStateOf<AnimatedImageDrawable?>(null) }
    LaunchedEffect(file) {
        animation = withContext(Dispatchers.IO) {
            try {
                previewSlots.withPermit {
                    ImageDecoder.decodeDrawable(ImageDecoder.createSource(file)) { decoder, info, _ ->
                        val longest = maxOf(info.size.width, info.size.height)
                        if (longest > 960) decoder.setTargetSize(
                            maxOf(1, info.size.width * 960 / longest),
                            maxOf(1, info.size.height * 960 / longest)
                        )
                    } as? AnimatedImageDrawable
                }
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                null
            }
        }
    }
    val drawable = animation
    if (drawable == null) {
        Image(firstFrame, "轻触关闭大图", modifier.clickable(onClick = close))
    } else {
        AndroidView(
            modifier = modifier,
            factory = { ImageView(it).apply {
                adjustViewBounds = true
                scaleType = ImageView.ScaleType.FIT_CENTER
                contentDescription = "GIF 表情，轻触关闭"
            } },
            update = {
                it.setOnClickListener { close() }
                if (it.drawable !== drawable) {
                    it.setImageDrawable(drawable)
                    drawable.start()
                }
            },
            onRelease = {
                drawable.stop()
                it.setImageDrawable(null)
            }
        )
    }
}

@Composable
private fun MediaVoice(file: File) {
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    var player by remember(file) { mutableStateOf<kotlinx.coroutines.Job?>(null) }
    var failure by remember(file) { mutableStateOf(false) }
    fun release() {
        val old = player
        player = null
        old?.cancel()
    }
    DisposableEffect(file) { onDispose { release() } }
    OutlinedButton(onClick = {
        if (player != null) {
            release()
        } else {
            failure = false
            if (context.livePrefs().voiceLevel() == VoiceLevel.Silent) {
                android.widget.Toast.makeText(context,"角色已静音，请先切换声音档位。",android.widget.Toast.LENGTH_SHORT).show()
            } else {
                val task = scope.launch(start = kotlinx.coroutines.CoroutineStart.LAZY) {
                    try { AvatarSound.talk(context) { playSpeechFile(file) } }
                    catch (e: CancellationException) { throw e }
                    catch (_: Exception) { failure = true }
                    finally { if (player === coroutineContext[kotlinx.coroutines.Job]) player = null }
                }
                player = task
                task.start()
            }
        }
    }) { Text(if (player == null) "播放语音" else "停止播放") }
    if (failure) Text("播放失败，请检查音频格式或重新合成", color = MaterialTheme.colorScheme.error)
}

@Composable
private fun StickerControl(path: String, id: String) {
    val scope = rememberCoroutineScope()
    var saved by remember(path, id) { mutableStateOf<JSONObject?>(null) }
    var label by remember(path, id) { mutableStateOf("") }
    var busy by remember(path, id) { mutableStateOf(true) }
    var error by remember(path, id) { mutableStateOf("") }
    suspend fun refresh(request: JSONObject? = null) {
        busy = true
        error = ""
        try {
            if (request != null) orcaCall(path, request)
            val items = JSONObject(orcaCall(path, chatRequest("stickers"))).getJSONArray("items")
            saved = items.rows { it }.find { it.string("media") == id }
        } catch (e: Exception) { error = chatError(e) }
        finally { busy = false }
    }
    LaunchedEffect(path, id) { refresh() }
    if (error.isNotEmpty()) Text(error, color = MaterialTheme.colorScheme.error)
    val item = saved
    if (item == null) {
        Text("收藏后，Agent 可向所有已启用的 QQ 私聊和群聊自动发送此图。")
        OutlinedTextField(label, { label = it.take(16) }, singleLine = true, label = { Text("表情名称，如开心") })
        TextButton(enabled = !busy && label.isNotBlank(), onClick = {
            scope.launch { refresh(chatRequest("add_sticker", "media" to id, "label" to label)) }
        }) { Text("收藏为 QQ 表情包") }
    } else {
        TextButton(enabled = !busy, onClick = {
            scope.launch { refresh(chatRequest("remove_sticker", "id" to item.string("id"))) }
        }) { Text("取消收藏「${item.string("label")}」并停止自动发送") }
    }
}
