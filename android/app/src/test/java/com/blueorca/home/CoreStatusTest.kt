package com.blueorca.home

import kotlinx.coroutines.CancellationException
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class CoreStatusTest {
    @get:org.junit.Rule val temp = org.junit.rules.TemporaryFolder()

    @Test fun reopensStoreThroughGeneratedBinding() {
        val path = temp.newFolder("本机 数据").absolutePath
        val first = initializeHome(path) as CoreStatus.Ready
        val storage = requireNotNull(first.storage)
        assertTrue(storage.schema >= 10u)
        assertTrue(storage.createdAt > 0L)
        assertEquals(first, initializeHome(path))
    }

    @Test fun fileInsteadOfDirectoryShowsStorageFailure() {
        assertEquals(CoreStatus.StorageFailed(false), initializeHome(temp.newFile().absolutePath))
    }

    @Test fun generatedBindingMatchesCliOnHost() {
        val cli = ProcessBuilder(System.getProperty("orca.cli"), "--version").start()
        val expected = cli.inputStream.bufferedReader().use { it.readText().trim() }
        assertEquals(0, cli.waitFor())
        assertTrue(expected.startsWith("orca "))
        assertEquals(CoreStatus.Ready(expected.removePrefix("orca ")), readCoreStatus())
    }

    @Test fun retriesAfterMissingLibrary() {
        var attempts = 0
        val load = {
            if (++attempts == 1) throw UnsatisfiedLinkError()
            "9.8.7-test"
        }
        assertEquals(CoreStatus.Failed, readCoreStatus(load))
        assertEquals(CoreStatus.Ready("9.8.7-test"), readCoreStatus(load))
    }

    @Test fun invalidVersionsNeverShowSuccess() {
        assertEquals(CoreStatus.Failed, readCoreStatus { "  " })
        assertEquals(CoreStatus.Failed, readCoreStatus { error("binding mismatch") })
    }

    @Test(expected = CancellationException::class)
    fun cancellationPropagates() {
        readCoreStatus { throw CancellationException() }
    }
}
