package com.blueorca.home

import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test

class VoiceInputTest {
    @Test fun thresholdMutesNoiseBeforeAndDuringSpeech() {
        val gate = SpeechGate(-40)
        val samples = byteArrayOf(1, 2)
        repeat(150) { assertFalse(gate.frame(327.0, samples)) }
        assertFalse(gate.speaking)
        assertTrue(gate.muted)
        assertArrayEquals(byteArrayOf(0, 0), samples)
        samples.fill(3)
        repeat(6) { gate.frame(328.0, samples) }
        assertTrue(gate.speaking)
        assertFalse(gate.muted)
        assertArrayEquals(byteArrayOf(3, 3), samples)
        repeat(99) { assertFalse(gate.frame(327.0, samples)) }
        assertArrayEquals(byteArrayOf(0, 0), samples)
        assertTrue(gate.frame(327.0))
    }

    @Test fun quieterSettingAdmitsSoftSpeechAndDisabledGateLeavesAudioUntouched() {
        val soft = SpeechGate(-55)
        val strict = SpeechGate(-30)
        repeat(12) { soft.frame(120.0); strict.frame(120.0) }
        assertTrue(soft.speaking)
        assertFalse(strict.speaking)
        val samples = byteArrayOf(5, 6)
        SpeechGate(null).frame(10.0, samples)
        assertArrayEquals(byteArrayOf(5, 6), samples)
    }

    @Test fun heldSpeechDoesNotEndOnLongPauses() {
        val gate = SpeechGate(free = false)
        repeat(10) { gate.frame(900.0) }
        assertTrue(gate.speaking)
        repeat(250) { assertFalse(gate.frame(0.0)) }
        assertFalse(gate.frame(900.0))
    }

    @Test fun cancellationAndReleaseAreFinalAndIsolated() = runBlocking {
        val canceled = VoicePress()
        val next = VoicePress()
        canceled.finish(false)
        canceled.finish(true)
        assertFalse(canceled.held)
        assertTrue(runCatching { canceled.awaitRelease() }.isFailure)
        assertTrue(next.held)
        next.finish(true)
        next.finish(false)
        assertFalse(next.held)
        next.awaitRelease()
    }
}
