package com.blueorca.home

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.assertNull
import org.junit.Test

class GithubUpdateTest {
    @Test fun acceptsUpdatesUpToNineHundredMiB() {
        val cap = 900L * 1024 * 1024
        assertTrue(GithubUpdate.validUpdateSize(cap))
        assertTrue(GithubUpdate.validUpdateSize(300L * 1024 * 1024))
        assertTrue(!GithubUpdate.validUpdateSize(cap + 1))
        assertTrue(!GithubUpdate.validUpdateSize(0))
    }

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

    @Test fun offlineManifestUsesAbiOrderAndUniversalFallback() {
        val apk = GithubUpdate.latestTermuxFallback(listOf("arm64-v8a", "armeabi-v7a"))
        assertEquals(35106607L, apk.size)
        assertEquals("72fdb596045116bf5ba1b5bdf5b26fddb9acc0bd074ad9f2da9eb0ae85e83a4e", apk.sha256)
        assertTrue(GithubUpdate.latestTermuxFallback(emptyList()).fileName.endsWith("_universal.apk"))
    }

    @Test fun prefersFastestOrManualChoiceAndKeepsFallbacksUnique() {
        val names = GithubUpdate.routeNames
        val rates = mapOf(names[1] to 120L, names[2] to 900L, names[0] to 0L)
        val auto = GithubUpdate.orderRoutes(rates, null, true)
        assertEquals(listOf(names[2], names[1], names[0]), auto.take(3))
        assertEquals(names.sorted(), auto.sorted())
        assertEquals(names[3], GithubUpdate.orderRoutes(rates, names[3], true).first())
        assertEquals(names, GithubUpdate.orderRoutes(emptyMap(), "unknown", true))
        assertEquals(listOf(names[0]), GithubUpdate.orderRoutes(emptyMap(), null, false))
    }
}
