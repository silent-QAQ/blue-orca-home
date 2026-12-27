package com.blueorca.home

import org.junit.Assert.*
import org.junit.Test

class AssistantTest {
    @Test fun silenceNeverStartsSpeechAndShortPausesReset() {
        val gate = SpeechGate()
        repeat(200) { assertFalse(gate.frame(10.0)) }
        repeat(3) { gate.frame(1200.0) }
        repeat(100) { assertFalse(gate.frame(10.0)) }
        assertFalse(gate.speaking)
        repeat(10) { gate.frame(900.0) }
        assertTrue(gate.speaking)
        repeat(99) { assertFalse(gate.frame(0.0)) }
        assertFalse(gate.frame(1200.0))
        repeat(99) { assertFalse(gate.frame(0.0)) }
        assertTrue(gate.frame(0.0))
    }

    @Test fun volumeChordNeedsOverlapAndReleaseToRearm() {
        val chord = VolumeChord()
        assertFalse(chord.key(true, true, 0))
        assertFalse(chord.key(true, false, 30))
        assertFalse(chord.key(false, true, 60))
        assertTrue(chord.key(true, true, 120))
        assertFalse(chord.key(true, true, 130))
        assertFalse(chord.key(false, false, 140))
        assertFalse(chord.key(true, false, 150))
        assertFalse(chord.key(true, true, 200))
        assertFalse(chord.key(false, true, 850))
    }

    @Test fun avatarDistinguishesHeadBodyAndScroll() {
        val fish = FishTouch()
        assertEquals("wink", fish.gesture(400,800,200f,300f,0f,2f,120,50))
        assertEquals("hearts", fish.gesture(400,800,202f,300f,0f,2f,310,40))
        assertEquals("sway", fish.gesture(400,800,200f,500f,0f,0f,920,40))
        assertEquals("stars", fish.gesture(400,800,200f,450f,0f,0f,1700,700))
        assertEquals("look_left", fish.gesture(400,800,200f,450f,-90f,0f,1900,100))
        assertNull(fish.gesture(400,800,200f,450f,-30f,80f,2000,90))
        assertNull(fish.gesture(400,800,200f,10f,0f,0f,2300,80))
    }

    @Test fun onlyOneBoundedTapOrDoneIsAccepted() {
        val raw = """{"action":"tap","label":"收藏","x":100,"y":250}"""
        assertEquals(PhoneStep("收藏",100,250), parsePhoneStep(raw))
        assertEquals(PhoneStep("完成"), parsePhoneStep("""{"action":"done","label":"完成"}"""))
        for (bad in listOf("-1","0","1000","null","0.5","\"500\"")) assertNull(parsePhoneStep(raw.replace("100",bad)))
        assertNull(parsePhoneStep(raw.replace("tap","swipe")))
        assertNull(parsePhoneStep(raw.replace("}", ""","extra":true}""")))
        assertNull(parsePhoneStep("[$raw,$raw]"))
        assertNull(parsePhoneStep(raw + raw))
    }
}
