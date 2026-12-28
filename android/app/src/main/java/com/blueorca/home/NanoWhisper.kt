package com.blueorca.home

import android.annotation.SuppressLint
import android.content.SharedPreferences
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import kotlinx.coroutines.*
import java.io.ByteArrayOutputStream
import kotlin.math.pow
import kotlin.math.sqrt

internal const val DEFAULT_GATE_DB = -42
internal val gateRange = -60..-15
internal fun SharedPreferences.gateDb() =
    getInt("voice_gate_db", DEFAULT_GATE_DB).coerceIn(gateRange)

internal fun SharedPreferences.noiseGateEnabled() =
    getBoolean("voice_noise_gate", SpeechMode.read(this) != SpeechMode.System)

internal fun SharedPreferences.captureMode(free: Boolean): SpeechMode {
    val mode = SpeechMode.read(this)
    return if (mode == SpeechMode.System && (free || noiseGateEnabled())) SpeechMode.Local else mode
}

// A release belongs to one gesture, including while the foreground service is starting.
internal class VoicePress {
    val id = System.nanoTime()
    private val result = CompletableDeferred<Boolean>()
    val held get() = !result.isCompleted
    fun finish(send: Boolean) { result.complete(send) }
    suspend fun awaitRelease() { check(result.await()) { "已取消录音。" } }
}

// 20 ms frames of mono signed PCM16. Count captured samples, not UI timers.
internal class SpeechGate(db: Int? = DEFAULT_GATE_DB, private val free: Boolean = true) {
    private val threshold = db?.let { 32768.0 * 10.0.pow(it.coerceIn(gateRange) / 20.0) }
    private var floor = 80.0
    private var hot = 0
    private var quiet = 0
    var speaking = false
        private set
    var muted = false
        private set

    fun frame(rms: Double, pcm: ByteArray? = null): Boolean {
        val voiced = rms >= (threshold ?: maxOf(300.0, floor * 3.0))
        muted = !voiced && threshold != null
        if (muted) pcm?.fill(0)
        if (!speaking) {
            if (!voiced && threshold == null) floor += (rms - floor) * .06
            hot = if (voiced) hot + 1 else 0
            speaking = hot >= 6
        }
        quiet = if (speaking && !voiced) quiet + 20 else 0
        return free && quiet >= 2000
    }
}

internal object NanoWhisper {
    private const val RATE = 16000
    private const val FRAME = RATE / 50

    @SuppressLint("MissingPermission") // Callers check RECORD_AUDIO before starting a session.
    suspend fun record(press: VoicePress?, prefs: SharedPreferences, onLevel: (Float) -> Unit = {},
                       onVoice: () -> Unit): ByteArray = withContext(Dispatchers.IO) {
        val channel = AudioFormat.CHANNEL_IN_MONO
        val format = AudioFormat.ENCODING_PCM_16BIT
        val min = AudioRecord.getMinBufferSize(RATE, channel, format)
        check(min > 0) { "无法初始化麦克风" }
        val mic = AudioRecord(MediaRecorder.AudioSource.VOICE_RECOGNITION, RATE, channel, format, maxOf(min, FRAME * 8))
        try {
            check(mic.state == AudioRecord.STATE_INITIALIZED) { "麦克风不可用" }
            check(press?.held != false) { "请重新按住说话。" }
            mic.startRecording()
            check(mic.recordingState == AudioRecord.RECORDSTATE_RECORDING) { "无法录音，请检查麦克风权限" }
            val db = if (prefs.noiseGateEnabled()) prefs.gateDb() else null
            val gate = SpeechGate(db, free = press == null)
            val pcm = ByteArrayOutputStream()
            val samples = ShortArray(FRAME)
            val bytes = ByteArray(FRAME * 2)
            // Retain only the last 400 ms while waiting, so the first syllable is preserved.
            val lead = ArrayDeque<ByteArray>()
            var frames = 0
            while (press?.held != false) {
                ensureActive()
                check(pcm.size() < RATE * 2 * 60) { "录音超过 60 秒，请分段说话。" }
                check(mic.read(samples, 0, FRAME, AudioRecord.READ_BLOCKING) == FRAME) { "录音中断，请重试" }
                var power = 0.0
                samples.forEachIndexed { i, sample ->
                    power += sample.toDouble() * sample
                    bytes[i * 2] = sample.toByte()
                    bytes[i * 2 + 1] = (sample.toInt() shr 8).toByte()
                }
                val rms = sqrt(power / FRAME)
                val end = gate.frame(rms, bytes)
                onLevel(if (gate.muted) 0f else sqrt((rms - 60).coerceAtLeast(0.0) / 5000).toFloat().coerceAtMost(1f))
                if (!gate.speaking) {
                    if (lead.size == 20) lead.removeFirst()
                    lead.addLast(bytes.copyOf())
                    check(++frames < 1500) { "30 秒内没有听到说话，已暂停录音。" }
                    continue
                }
                if (pcm.size() == 0) {
                    withContext(Dispatchers.Main) { onVoice() }
                    lead.forEach { pcm.write(it) }
                    lead.clear()
                }
                pcm.write(bytes)
                if (end) break
            }
            press?.awaitRelease()
            check(gate.speaking) { "没听清，请靠近麦克风或调低降噪阈值。" }
            pcm.toByteArray()
        } finally {
            runCatching { mic.stop() }
            mic.release()
        }
    }
}
