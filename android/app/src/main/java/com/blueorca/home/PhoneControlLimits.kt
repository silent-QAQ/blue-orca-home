package com.blueorca.home

import kotlin.math.abs

internal object PhoneControlLimits {
    const val SESSION_MS = 5 * 60 * 1000L
    const val PROPOSAL_MS = 30_000L
    const val MAX_TAPS = 12
    const val SAMPLE_WIDTH = 64
    const val SAMPLE_HEIGHT = 96
}

internal fun tapPixel(coordinate: Int, size: Int): Float = coordinate * size / 1000f

internal fun sameTapFrame(previous: IntArray, current: IntArray, x: Int, y: Int): Boolean {
    val width = PhoneControlLimits.SAMPLE_WIDTH
    val height = PhoneControlLimits.SAMPLE_HEIGHT
    if (previous.size != width * height || current.size != previous.size) return false
    val column = x * width / 1000
    val row = y * height / 1000
    var changes = 0
    for (i in current.indices) {
        if (pixelChanged(previous[i], current[i])) {
            if (abs(i % width - column) <= 2 && abs(i / width - row) <= 2) return false
            if (++changes >= current.size / 20) return false
        }
    }
    return true
}

private fun pixelChanged(old: Int, fresh: Int): Boolean =
    abs((old shr 16 and 255) - (fresh shr 16 and 255)) +
        abs((old shr 8 and 255) - (fresh shr 8 and 255)) + abs((old and 255) - (fresh and 255)) > 96

internal fun hasClickFeedback(previous: IntArray, current: IntArray, x: Int, y: Int): Boolean {
    val width = PhoneControlLimits.SAMPLE_WIDTH
    val height = PhoneControlLimits.SAMPLE_HEIGHT
    if (previous.size != width * height || current.size != previous.size) return false
    val column = x * width / 1000
    val row = y * height / 1000
    var changed = 0
    for (i in current.indices) {
        if (!pixelChanged(previous[i], current[i])) continue
        if (abs(i % width - column) <= 2 && abs(i / width - row) <= 2) return true
        if (++changed >= current.size / 20) return true
    }
    return false
}
