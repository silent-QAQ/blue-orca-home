package com.blueorca.home

import com.blueorca.home.ffi.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class ConnectionsTest {
    @get:Rule val temp = TemporaryFolder()
    private val path get() = temp.root.absolutePath
    private val draft = ConnectionInfo("id", "测试", "openai-compatible", "https://example.invalid/v1", true, 60u, 0L, false)
    private var sealedFor: ByteArray? = null
    private val fake = object : DeviceKey {
        override fun seal(context: ByteArray): ByteArray? {
            sealedFor = context
            return ByteArray(40) { 1 }
        }
        override fun check(context: ByteArray, envelope: ByteArray) =
            context.contentEquals(sealedFor) && envelope.contentEquals(ByteArray(40) { 1 })
    }

    @Test fun roundTripThroughBinding() {
        initializeStorage(path)
        saveConnection(path, draft, false, true, fake)
        val first = listConnections(path).single()
        assertTrue(first.hasKey)
        assertTrue(checkConnectionKey(path, first, fake))
        assertFalse(checkConnectionKey(path, first.copy(protocol = "custom"), fake))
        assertThrows(ConnectionException.KeyRequired::class.java) {
            saveConnection(path, first.copy(baseUrl = "https://other.invalid"), false, false, fake)
        }
        saveConnection(path, first.copy(enabled = false), false, false, fake)
        val second = listConnections(path).single()
        assertFalse(second.enabled)
        assertTrue(checkConnectionKey(path, second, fake))
        assertThrows(ConnectionException.Conflict::class.java) { deleteConnection(path, first.id, first.revision) }
        saveConnection(path, second, true, false, fake)
        val last = listConnections(path).single()
        assertFalse(last.hasKey)
        deleteConnection(path, last.id, last.revision)
        assertTrue(listConnections(path).isEmpty())
    }

    @Test fun failedEncryptionDoesNotReplaceExistingConnection() {
        initializeStorage(path)
        saveConnection(path, draft, false, true, fake)
        val first = listConnections(path).single()
        assertThrows(ConnectionException.KeyUnavailable::class.java) {
            saveConnection(path, first.copy(name = "不应保存"), false, true, ProviderKey())
        }
        assertEquals(first, listConnections(path).single())
        assertTrue(checkConnectionKey(path, first, fake))
    }
}
