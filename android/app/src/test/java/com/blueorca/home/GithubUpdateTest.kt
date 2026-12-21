package com.blueorca.home

import org.junit.Assert.assertEquals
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
}
