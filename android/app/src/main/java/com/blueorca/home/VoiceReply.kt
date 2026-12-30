package com.blueorca.home

import android.content.Context
import android.media.AudioAttributes
import android.media.MediaPlayer
import android.speech.tts.TextToSpeech
import android.speech.tts.UtteranceProgressListener
import kotlinx.coroutines.*
import java.io.File

// The STT engine only selects the input path. Resolve the output binding once per
// committed turn, keeping the same model even for a multi-part reply.
internal suspend fun readVoiceReply(
    context: Context, thread: ChatThread, turnId: String, stage: (String) -> Unit
) {
    AvatarSound.talk(context) { synthesizeReply(context,thread,turnId,stage) }
}

private suspend fun synthesizeReply(
    context: Context, thread: ChatThread, turnId: String, stage: (String) -> Unit
) {
    val reply = thread.history.lastOrNull { it.turnId == turnId && it.role == "assistant" }?.text ?: return
    val existing = replyVoiceMarker.find(reply)?.groupValues?.get(1)
    if (existing != null) {
        stage("正在播放本轮已合成的语音")
        playVoice(thread.path, existing)
        return
    }
    // A refused or unsuccessful voice_say must not be silently issued again.
    thread.rejectedSpeech?.takeIf { it.first == turnId }?.let { error(it.second) }
    val text = replyPlainText(reply)
    if (text.isEmpty()) return
    val snapshot = ChatSnapshot(mediaRequest(thread.path, chatRequest("snapshot")), emptyList())
    val model = snapshot.bound("tts")
    if (model == null) {
        check(!snapshot.configured("tts")) { "绑定的文字转语音模型不可用，请检查 API 连接。" }
        stage("正在使用系统朗读 · 未绑定文字转语音模型")
        speakOnDevice(context.applicationContext, text, turnId)
        return
    }
    for (part in speechParts(text, 2000)) {
        currentCoroutineContext().ensureActive()
        stage("正在合成 · ${model.name}")
        try {
            val audio = mediaRequest(thread.path, chatRequest("media_tts", "purpose" to "tts",
                "model_id" to model.id, "text" to part))
            stage("正在播放 · ${model.name}")
            playVoice(thread.path, audio.getString("id"))
        } catch (e: CancellationException) { throw e }
        catch (e: Exception) {
            error("${model.name}：${chatError(e)}")
        }
    }
}

// The speech API accepts at most 2,000 Unicode characters. Prefer sentence
// boundaries and avoid splitting a surrogate pair at the request limit.
private fun speechParts(text: String, limit: Int): Sequence<String> = sequence {
    var start = 0
    while (start < text.length) {
        var end = minOf(start + limit, text.length)
        if (end < text.length) {
            val split = text.lastIndexOfAny(charArrayOf('。', '！', '？', '\n', '.', '!', '?'), end - 1)
            if (split >= start + limit / 2) end = split + 1
            if (text[end - 1].isHighSurrogate()) end--
        }
        val part = text.substring(start, end).trim()
        if (part.isNotEmpty()) yield(part)
        start = end
    }
}

private suspend fun playVoice(path: String, id: String) {
    val media = mediaRequest(path, chatRequest("media_open", "id" to id))
    check(media.getString("mime").startsWith("audio/")) { "未收到可播放的语音。" }
    playSpeechFile(File(path, media.getString("id")))
}

internal suspend fun playSpeechFile(file: File?, asset: android.content.res.AssetFileDescriptor? = null) = coroutineScope {
    val player = MediaPlayer()
    val finished = CompletableDeferred<Boolean>()
    var tracking: Job? = null
    try {
        player.setAudioAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA)
            .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build())
        player.setOnErrorListener { _, _, _ -> finished.complete(false); true }
        player.setOnCompletionListener { finished.complete(true) }
        player.setOnPreparedListener {
            if (!finished.isCompleted && isActive) runCatching {
                it.start()
                AvatarSound.start(it)
                tracking = launch { AvatarSound.follow(player,file,asset) }
            }.onFailure { finished.complete(false) }
        }
        if (asset==null) player.setDataSource(requireNotNull(file).absolutePath)
        else player.setDataSource(asset.fileDescriptor,asset.startOffset,asset.length)
        player.prepareAsync()
        check(withTimeoutOrNull(600_000) { finished.await() } == true) { "语音播放失败，请检查音频格式。" }
    } finally {
        finished.cancel()
        tracking?.cancel()
        AvatarSound.stop(player)
        player.release()
    }
}

private suspend fun speakOnDevice(context: Context, text: String, turnId: String) {
    val initialized = CompletableDeferred<Boolean>()
    val engine = TextToSpeech(context) { initialized.complete(it == TextToSpeech.SUCCESS) }
    try {
        check(withTimeoutOrNull(10_000) { initialized.await() } == true) { "系统朗读不可用，请绑定文字转语音模型。" }
        for ((index, part) in speechParts(text, TextToSpeech.getMaxSpeechInputLength()).withIndex()) {
            val id = "$turnId:$index"
            val done = CompletableDeferred<Boolean>()
            engine.setOnUtteranceProgressListener(object : UtteranceProgressListener() {
                override fun onStart(utteranceId: String?) { if (utteranceId == id && !done.isCompleted) AvatarSound.start(engine) }
                override fun onDone(utteranceId: String?) { if (utteranceId == id) done.complete(true) }
                @Deprecated("TTS callback")
                override fun onError(utteranceId: String?) { if (utteranceId == id) done.complete(false) }
            })
            try {
                check(engine.speak(part, TextToSpeech.QUEUE_FLUSH, null, id) == TextToSpeech.SUCCESS &&
                    withTimeoutOrNull(600_000) { done.await() } == true) { "系统朗读失败。" }
            } finally {
                done.cancel()
                AvatarSound.stop(engine)
            }
        }
    } finally { engine.stop(); engine.shutdown(); AvatarSound.stop(engine) }
}
