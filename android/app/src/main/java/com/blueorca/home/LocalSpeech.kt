package com.blueorca.home

import android.content.Context
import android.content.SharedPreferences
import kotlinx.coroutines.*
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.vosk.Model
import org.vosk.Recognizer
import java.io.File
import java.io.IOException
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.util.zip.ZipInputStream

internal enum class SpeechMode(val title: String) {
    Local("本地中文 · 离线（默认）"),
    Online("NanoWhisper · 在线"),
    System("系统识别 · 仅单次");

    companion object {
        fun read(prefs: SharedPreferences): SpeechMode {
            val saved = prefs.getString("speech_mode", null)
            return entries.find { it.name == saved }
                ?: if (prefs.getBoolean("system_speech", false)) System else Local
        }
    }
}

// The bundled model is immutable. Only publish a complete directory; never expose
// recordings or model files through the chat/media store or the backup exporter.
private const val MODEL = "vosk-model-small-cn-0.22"
private val installLock = Mutex()

private suspend fun modelDirectory(context: Context): File = installLock.withLock {
    val root = context.noBackupFilesDir
    val destination = File(root, MODEL)
    if (destination.isDirectory) return@withLock destination
    val staging = Files.createTempDirectory(root.toPath(), "speech-").toFile()
    try {
        ZipInputStream(context.assets.open("speech/$MODEL.zip").buffered()).use { zip ->
            while (true) {
                val entry = zip.nextEntry ?: break
                if (entry.isDirectory) continue
                require(entry.name.startsWith("$MODEL/"))
                val file = File(staging, entry.name.removePrefix("$MODEL/"))
                require(file.canonicalPath.startsWith(staging.canonicalPath + File.separator))
                file.parentFile?.mkdirs()
                file.outputStream().use { zip.copyTo(it, 65536) }
            }
        }
        check(File(staging, "am/final.mdl").isFile) { "安装包缺少中文语音模型。" }
        Files.move(staging.toPath(), destination.toPath(), StandardCopyOption.ATOMIC_MOVE)
        destination
    } finally { staging.deleteRecursively() }
}

// One native model per voice session, shared across utterances and freed on dismissal.
internal class LocalSpeech : AutoCloseable {
    private val timer = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var eviction: Job? = null
    private var directory: File? = null
    private var model: Model? = null
    private var closed = false

    @Synchronized fun releaseIdle() {
        eviction?.cancel()
        eviction = null
        model?.close()
        model = null
    }

    private fun acquire(): Model {
        check(!closed)
        eviction?.cancel()
        eviction = null
        return model ?: Model(checkNotNull(directory).absolutePath).also { model = it }
    }

    private fun scheduleRelease() {
        val seconds = Performance.current.idleSeconds
        if (seconds == 0) releaseIdle() else eviction = timer.launch {
            delay(seconds * 1000L)
            synchronized(this@LocalSpeech) { if (isActive) releaseIdle() }
        }
    }

    suspend fun prepare(context: Context) = withContext(Dispatchers.IO) {
        try {
            val directory = modelDirectory(context)
            ensureActive()
            synchronized(this@LocalSpeech) {
                check(!closed)
                this@LocalSpeech.directory = directory
                Performance.register(this@LocalSpeech)
                if (Performance.current.idleSeconds > 0) {
                    acquire()
                    scheduleRelease()
                }
            }
        } catch (_: IOException) {
            error("无法加载本地中文模型，请检查手机存储空间。")
        }
    }

    suspend fun transcribe(audio: ByteArray): String = withContext(Dispatchers.Default) {
        val segments = mutableListOf<String>()
        fun collect(raw: String) {
            val text = JSONObject(raw).optString("text").trim()
            if (text.isNotEmpty()) segments.add(text)
        }
        synchronized(this@LocalSpeech) {
            try {
                Recognizer(acquire(), 16000f).use { recognizer ->
                    val chunk = ByteArray(6400)
                    for (offset in audio.indices step chunk.size) {
                        ensureActive()
                        val length = minOf(chunk.size, audio.size - offset)
                        audio.copyInto(chunk, 0, offset, offset + length)
                        if (recognizer.acceptWaveForm(chunk, length)) collect(recognizer.result)
                    }
                    collect(recognizer.finalResult)
                }
            } finally { scheduleRelease() }
        }
        val result = segments.joinToString(" ").replace(Regex("(?<=[\\u3400-\\u9fff]) +(?=[\\u3400-\\u9fff])"), "")
        check(result.isNotBlank()) { "没听清，请靠近麦克风再说一次。" }
        result
    }

    @Synchronized override fun close() {
        closed = true
        Performance.unregister(this)
        timer.cancel()
        releaseIdle()
    }
}
