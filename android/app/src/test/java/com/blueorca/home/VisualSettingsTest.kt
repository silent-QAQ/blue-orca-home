package com.blueorca.home

import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File

class VisualSettingsTest {
    @get:Rule val dir = TemporaryFolder()

    @Test fun wholeRingSectorsAreTappableButCentreAndCornersAreNot() {
        assertEquals(-1, ringIndex(0f, 0f, 100f, 5))
        assertEquals(-1, ringIndex(90f, 90f, 100f, 5))
        assertEquals(0, ringIndex(0f, -41f, 100f, 5))
        assertEquals(0, ringIndex(-18f, -96f, 100f, 5))
        assertEquals(1, ringIndex(80f, -10f, 100f, 5))
        assertEquals(2, ringIndex(35f, 60f, 100f, 5))
        assertEquals(3, ringIndex(-35f, 60f, 100f, 5))
        assertEquals(4, ringIndex(-80f, -10f, 100f, 5))
        assertEquals(6, ringIndex(-80f, 0f, 100f, 8))
    }

    @Test fun firstImportCreatesDirectoryAndBadReplacementPreservesBackground() {
        val file = File(dir.root, "live2d/background-image")
        replaceVisual(file, "first".byteInputStream(), 5) { assertEquals("first", it.readText()) }
        for (bad in listOf("", "too large", "bad")) {
            assertThrows(IllegalArgumentException::class.java) {
                replaceVisual(file, bad.byteInputStream(), 5) { require(it.readText() != "bad") }
            }
            assertEquals("first", file.readText())
            assertEquals(1, file.parentFile!!.list()!!.size)
        }
        replaceVisual(file, "next".byteInputStream(), 5) {}
        assertEquals("next", file.readText())
    }

    @Test fun registeredExpressionAndMotionDriveSeparateParametersAndSurviveReload() {
        val action = FishAction("开心点头", "nod", "hearts", 1600, 80)
        val saved = fishDefaults + action
        assertEquals(saved, decodeActions(encodeActions(saved)))
        val ids = (listOf("ParamAngleY2") + extras).toTypedArray()
        val values = FloatArray(ids.size)
        action.applyTo(ids, values, .25)
        assertTrue(values[0] < -10f)
        assertEquals(.8f, values[ids.indexOf("Param98")], .001f)
        assertThrows(IllegalArgumentException::class.java) { encodeActions(saved + action) }
        assertFalse(action.copy(id = "bad]]").valid())
        assertFalse(action.copy(face = "unknown").valid())
        assertFalse(action.copy(duration = 0).valid())
    }
}
