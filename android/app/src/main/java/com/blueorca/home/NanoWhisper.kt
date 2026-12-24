package com.blueorca.home

import android.annotation.SuppressLint
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import kotlinx.coroutines.*
import java.io.ByteArrayOutputStream
import kotlin.math.sqrt

// 20 ms frames of mono signed PCM16. Count captured samples, not UI timers.
internal class SpeechGate(private val silenceMs: Int = 2000) {
    private var floor = 80.0
    private var hot = 0
    private var quiet = 0
    var speaking = false
        private set

    fun frame(rms: Double): Boolean {
        val voiced = rms > maxOf(300.0, floor * 3.0)
        if (!speaking) {
            if (!voiced) floor += (rms - floor) * .06
            hot = if (voiced) hot + 1 else 0
            speaking = hot >= 6
        }
        quiet = if (speaking && !voiced) quiet + 20 else 0
        return quiet >= silenceMs
    }
}

internal object NanoWhisper {
    private const val RATE = 16000
    private const val FRAME = RATE / 50

    @SuppressLint("MissingPermission") // Callers check RECORD_AUDIO before starting a session.
    suspend fun record(free: Boolean, onLevel: (Float) -> Unit = {}, onVoice: () -> Unit): ByteArray = withContext(Dispatchers.IO) {
        val channel = AudioFormat.CHANNEL_IN_MONO
        val format = AudioFormat.ENCODING_PCM_16BIT
        val min = AudioRecord.getMinBufferSize(RATE, channel, format)
        check(min > 0) { "无法初始化麦克风" }
        val mic = AudioRecord(MediaRecorder.AudioSource.VOICE_RECOGNITION, RATE, channel, format, maxOf(min, FRAME * 8))
        try {
            check(mic.state == AudioRecord.STATE_INITIALIZED) { "麦克风不可用" }
            mic.startRecording()
            check(mic.recordingState == AudioRecord.RECORDSTATE_RECORDING) { "无法录音，请检查麦克风权限" }
            val gate = SpeechGate(if (free) 2000 else 1000)
            val pcm = ByteArrayOutputStream()
            val samples = ShortArray(FRAME)
            val bytes = ByteArray(FRAME * 2)
            // Retain only the last 400 ms while waiting, so the first syllable is preserved.
            val lead = ArrayDeque<ByteArray>()
            var frames = 0
            while (pcm.size() < RATE * 2 * 60) {
                ensureActive()
                check(mic.read(samples, 0, FRAME, AudioRecord.READ_BLOCKING) == FRAME) { "录音中断，请重试" }
                var power = 0.0
                samples.forEachIndexed { i, sample ->
                    power += sample.toDouble() * sample
                    bytes[i * 2] = sample.toByte()
                    bytes[i * 2 + 1] = (sample.toInt() shr 8).toByte()
                }
                val rms = sqrt(power / FRAME)
                onLevel(sqrt((rms - 60).coerceAtLeast(0.0) / 5000).toFloat().coerceAtMost(1f))
                val end = gate.frame(rms)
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
            pcm.toByteArray()
        } finally {
            runCatching { mic.stop() }
            mic.release()
        }
    }
}
