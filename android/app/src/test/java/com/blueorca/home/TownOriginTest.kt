package com.blueorca.home

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class TownOriginTest {
    @Test fun acceptsOnlySecureOrigins() {
        assertEquals("https://town.example", townOrigin(" https://Town.example:443/ "))
        assertEquals("https://127.0.0.1:35757", townOrigin("https://127.0.0.1:35757"))
        for (bad in listOf("http://town.example", "file:///tmp/a", "https://a@b", "https://x/path",
            "https://x?token=a", "https://x#fragment", "https://x:0", "https://x:65536", "")) {
            assertNull(bad, townOrigin(bad))
        }
    }
}
