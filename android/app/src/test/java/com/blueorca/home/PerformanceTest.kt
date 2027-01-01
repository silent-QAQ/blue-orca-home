package com.blueorca.home

import org.junit.Assert.assertEquals
import org.junit.Test

class PerformanceTest {
    @Test fun choosesConservativeAutomaticModes() {
        assertEquals(Budget.Small, Budget.detect(4096, 256, false))
        assertEquals(Budget.Small, Budget.detect(8192, 256, true))
        assertEquals(Budget.Medium, Budget.detect(6144, 256, false))
        assertEquals(Budget.Full, Budget.detect(8192, 512, false))
    }

    @Test fun sparseHistorySurvivesShortPagesAndNewArrivals() {
        val window = HistoryWindow()
        val data = (1L..101L step 2).map { ChatLine(it, "user", "row-$it", "") }
        window.replace(data.takeLast(4), 4)
        val visited = window.rows.toMutableList()
        val pages = mutableListOf<List<ChatLine>>()
        while (window.rows.first().seq > 1) {
            pages.add(window.rows)
            val end = requireNotNull(window.before(true, false))
            val page = data.filter { it.seq < end }.takeLast(if (end == 95L) 1 else 4)
            window.replace(page, 4, more = true)
            visited.addAll(0, window.rows)
        }
        assertEquals(data, visited)
        val changed = data + ChatLine(103, "assistant", "new", "")
        for (expected in pages.asReversed()) {
            val end = requireNotNull(window.before(false, true))
            window.replace(changed.filter { it.seq < end }.takeLast(expected.size), 4, forward = true)
            assertEquals(expected, window.rows)
        }
        assertEquals(false, window.newer)
        window.replace(changed, 4)
        assertEquals(changed.takeLast(4), window.rows)
        window.replace(emptyList(), 24)
        assertEquals(0, window.rows.size)
    }
}
