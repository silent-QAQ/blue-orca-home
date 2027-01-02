package com.blueorca.home

import org.junit.Assert.*
import org.junit.Test

class PhoneControlFrameTest {
    private val width = PhoneControlLimits.SAMPLE_WIDTH
    private val height = PhoneControlLimits.SAMPLE_HEIGHT
    private val original = IntArray(width * height) { 0xff000000.toInt() }

    @Test fun tapIsRejectedWhenItsTargetChangesEvenIfTheRestOfTheScreenMatches() {
        val updated = original.copyOf()
        updated[height / 2 * width + width / 2] = -1
        assertFalse(sameTapFrame(original, updated, 500, 500))
        assertTrue(sameTapFrame(original, updated, 200, 200))
    }

    @Test fun changeAwayFromTargetCanBeSmallButCannotReplaceTheScreen() {
        val updated = original.copyOf()
        updated[0] = -1
        assertTrue(sameTapFrame(original, updated, 500, 500))
        updated.fill(-1, 0, width * 8)
        assertFalse(sameTapFrame(original, updated, 500, 500))
        assertFalse(sameTapFrame(original, updated.copyOf(12), 500, 500))
    }

    @Test fun automaticModeNeedsVisibleFeedbackBeforeAnotherStep() {
        val updated = original.copyOf()
        assertFalse(hasClickFeedback(original, updated, 500, 500))
        updated[0] = -1
        assertFalse(hasClickFeedback(original, updated, 500, 500))
        updated[height / 2 * width + width / 2] = -1
        assertTrue(hasClickFeedback(original, updated, 500, 500))
        updated.fill(-1, 0, width * 8)
        assertTrue(hasClickFeedback(original, updated, 200, 200))
    }
}
