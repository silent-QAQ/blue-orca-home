package com.blueorca.home

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.assertNull
import org.junit.Test

class GithubUpdateTest {
    @Test
    fun parsesOnlyMonotonicBuildTags() {
        assertEquals(10L, GithubUpdate.parseBuildCode("v0.1.0-build10"))
        assertEquals(2147483647L, GithubUpdate.parseBuildCode("v1.0-build2147483647"))
        assertNull(GithubUpdate.parseBuildCode("v0.1.0"))
        assertNull(GithubUpdate.parseBuildCode("v0.1.0-build0"))
        assertNull(GithubUpdate.parseBuildCode("v0.1.0-build10-preview"))
    }
    @Test
    fun selectsDeviceSpecificTermuxApkAndPinnedChecksum() {
        val tag = "v0.118.3"
        val name = "termux-app_v0.118.3+github-debug_arm64-v8a.apk"
        val checksum = "a".repeat(64)
        val result = GithubUpdate.latestTermuxAsset(tag, listOf(name to 35_000_000L), "$checksum  $name\n", listOf("arm64-v8a", "x86_64"))
        assertEquals(name, result.fileName)
        assertEquals(checksum, result.sha256)
        assertTrue(result.downloadUrl.contains("%2Bgithub-debug_arm64-v8a.apk"))
    }

    @Test
    fun rejectsMismatchedTermuxChecksum() {
        val name = "termux-app_v0.118.3+github-debug_universal.apk"
        try {
            GithubUpdate.latestTermuxAsset("v0.118.3", listOf(name to 1000L), "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb  unrelated.apk\n", listOf("mips"))
            throw AssertionError("Mismatched checksum accepted")
        } catch (expected: IllegalStateException) {
            assertTrue(expected.message.orEmpty().contains("校验"))
        }
    }
    @Test fun fallsBackToUniversalApk() {
        val name = "termux-app_v0.118.3+github-debug_universal.apk"
        val sum = "a".repeat(64)
        assertEquals(name, GithubUpdate.latestTermuxAsset("v0.118.3", listOf(name to 1000L), "$sum  $name", listOf("mips")).fileName)
    }
}
