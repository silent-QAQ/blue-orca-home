package com.blueorca.home

import android.content.Context
import android.content.SharedPreferences
import android.media.*
import android.os.SystemClock
import kotlinx.coroutines.*
import java.io.File
import java.nio.ByteOrder
import kotlin.math.*

internal enum class VoiceLevel(val title: String, val short: String) {
    Silent("全部关闭", "已静音"), Dialogue("仅保留对话语音", "仅对话"), All("全部打开", "全开")
}
internal fun SharedPreferences.voiceLevel() = VoiceLevel.entries.getOrNull(getInt("voice_level",2)) ?: VoiceLevel.All
internal fun SharedPreferences.setVoiceLevel(level: VoiceLevel) {
    edit().putInt("voice_level",level.ordinal).apply()
    AvatarSound.changed(level)
}
internal fun Context.voiceFile(id: String): File {
    require(id.matches(Regex("[a-f0-9-]{36}")))
    return File(filesDir,"avatar-voices/$id")
}

// One audio owner in the app process. A wallpaper and a preview can observe the same action nonce.
internal object AvatarSound {
    private val scope = CoroutineScope(SupervisorJob()+Dispatchers.Main.immediate)
    private var nonce = 0L
    private var effect: Job? = null
    private var dialogue: Job? = null
    private val conversations = mutableSetOf<Job>()
    fun beginConversation(owner: Job) {
        conversations.add(owner)
        effect?.cancel()
    }
    fun endConversation(owner: Job) { conversations.remove(owner) }
    fun characterChanged() { effect?.cancel() }
    @Volatile private var speaking: Any? = null
    @Volatile private var level = -1f
    fun mouth(): Float {
        if (speaking == null) return -1f
        if (level >= 0f) return level
        val t = SystemClock.uptimeMillis()/1000.0
        return (.12+.74*abs(sin(15*t)*cos(6*t))).toFloat()
    }
    fun start(owner: Any) { level = -1f; speaking = owner }
    fun stop(owner: Any) { if (speaking === owner) speaking = null }
    fun changed(mode: VoiceLevel) {
        if (mode != VoiceLevel.All) effect?.cancel()
        if (mode == VoiceLevel.Silent) dialogue?.cancel()
    }
    fun trigger(app: Context, action: FishAction, event: Long, avatar: String) {
        scope.launch {
            val prefs = app.livePrefs()
            if (event <= nonce || prefs.getLong("action_nonce",0L) != event || prefs.avatarId() != avatar ||
                SystemClock.elapsedRealtimeNanos()-event !in 0..1_000_000_000L) return@launch
            nonce = event
            effect(app,action,if (avatar==DEFAULT_AVATAR) fishLine(action.voiceKey()) else null)
        }
    }
    fun effect(app: Context, action: FishAction, line: FishLine?) {
        scope.launch {
            val prefs=app.livePrefs()
            effect?.cancel()
            if (conversations.isNotEmpty() || dialogue?.isActive == true || prefs.voiceLevel() != VoiceLevel.All) return@launch
            val clip = action.voices.randomOrNull()
            if (clip==null && line==null) return@launch
            effect = launch {
                try { if (clip!=null) playSpeechFile(app.voiceFile(clip)) else line?.play(app) }
                catch (e: CancellationException) { throw e }
                catch (_: Exception) { android.widget.Toast.makeText(app,"动作配音无法播放，请重新绑定。",android.widget.Toast.LENGTH_SHORT).show() }
            }
        }
    }
    suspend fun talk(context: Context, block: suspend () -> Unit) = withContext(Dispatchers.Main.immediate) {
        if (context.livePrefs().voiceLevel() == VoiceLevel.Silent) return@withContext
        effect?.cancel()
        dialogue?.cancel()
        // Keep mute local to playback; the free-voice loop must continue listening afterwards.
        supervisorScope {
            val task = async(start=CoroutineStart.LAZY) { block() }
            dialogue = task
            try { task.await() }
            catch (_: CancellationException) { currentCoroutineContext().ensureActive() }
            finally { if (dialogue === task) dialogue = null }
        }
    }
    suspend fun follow(player: MediaPlayer, file: File?, asset: android.content.res.AssetFileDescriptor? = null) = coroutineScope {
        val envelope = Envelope()
        launch(Dispatchers.IO) { runCatching { envelope.decode(file,asset) } }
        while (isActive && speaking === player) {
            val bin = runCatching { player.currentPosition/40 }.getOrNull() ?: break
            level = envelope.at(bin)
            delay(35)
        }
    }
}

// Decode the local speech track in the background. Only retain one scalar per 40 ms,
// indexed by the actual player clock (including seeks and pauses), never microphone audio.
private class Envelope {
    private val levels = FloatArray(15000)
    @Volatile private var size = 0
    fun at(i: Int) = if (i in 0 until size) levels[i] else -1f
    suspend fun decode(file: File?, asset: android.content.res.AssetFileDescriptor?) {
        val source = MediaExtractor()
        var codec: MediaCodec? = null
        try {
            if (asset==null) source.setDataSource(requireNotNull(file).path)
            else source.setDataSource(asset.fileDescriptor,asset.startOffset,asset.length)
            val index = (0 until source.trackCount).first { source.getTrackFormat(it).getString(MediaFormat.KEY_MIME)?.startsWith("audio/") == true }
            source.selectTrack(index)
            val format = source.getTrackFormat(index)
            val decoder = MediaCodec.createDecoderByType(requireNotNull(format.getString(MediaFormat.KEY_MIME)))
            codec = decoder
            decoder.configure(format,null,null,0)
            decoder.start()
            val info = MediaCodec.BufferInfo()
            var eos = false
            var samples = 0
            var sum = 0.0
            while (currentCoroutineContext().isActive && size < levels.size) {
                val slot = if (eos) -1 else decoder.dequeueInputBuffer(5000)
                if (slot >= 0) {
                    val len = source.readSampleData(requireNotNull(decoder.getInputBuffer(slot)),0)
                    eos = len < 0
                    decoder.queueInputBuffer(slot,0,max(0,len),max(0L,source.sampleTime),if (eos) MediaCodec.BUFFER_FLAG_END_OF_STREAM else 0)
                    if (!eos) source.advance()
                }
                val out = decoder.dequeueOutputBuffer(info,5000)
                if (out < 0) continue
                try {
                    val fmt = decoder.outputFormat
                    val count = fmt.getInteger(MediaFormat.KEY_SAMPLE_RATE)*fmt.getInteger(MediaFormat.KEY_CHANNEL_COUNT)/25
                    val pcm = requireNotNull(decoder.getOutputBuffer(out)).order(ByteOrder.LITTLE_ENDIAN)
                    val floating = fmt.containsKey(MediaFormat.KEY_PCM_ENCODING) && fmt.getInteger(MediaFormat.KEY_PCM_ENCODING)==AudioFormat.ENCODING_PCM_FLOAT
                    while (pcm.remaining() >= (if (floating) 4 else 2) && size < levels.size) {
                        val v = if (floating) pcm.float.toDouble() else pcm.short/32768.0
                        sum += v*v
                        if (++samples >= count) {
                            levels[size] = (sqrt(sum/samples)*5.4).toFloat().coerceIn(0f,1f)
                            size++
                            samples=0; sum=0.0
                        }
                    }
                } finally { decoder.releaseOutputBuffer(out,false) }
                if (info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM != 0) break
            }
        } finally { codec?.release(); source.release() }
    }
}
