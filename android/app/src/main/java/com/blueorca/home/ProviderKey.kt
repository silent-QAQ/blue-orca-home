package com.blueorca.home

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import com.blueorca.home.ffi.DeviceKey
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

private const val ALIAS = "bo.provider.v1"
private const val STORE = "AndroidKeyStore"
private const val AES_GCM = "AES/GCM/NoPadding"

@Synchronized
private fun deviceSecret(create: Boolean): SecretKey {
    val store = KeyStore.getInstance(STORE).apply { load(null) }
    (store.getKey(ALIAS, null) as? SecretKey)?.let { return it }
    check(create && !store.containsAlias(ALIAS))
    val spec = KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
        .setKeySize(256).setBlockModes(KeyProperties.BLOCK_MODE_GCM)
        .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).build()
    return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, STORE).apply { init(spec) }.generateKey()
}

// The callback owns the input buffer for one synchronous save only.
internal class ProviderKey(private val input: ByteArray? = null) : DeviceKey, AutoCloseable {
    override fun close() { input?.fill(0) }

    override fun seal(context: ByteArray): ByteArray? = try {
        val bytes = requireNotNull(input)
        require(bytes.size in 1..4096)
        val cipher = Cipher.getInstance(AES_GCM)
        cipher.init(Cipher.ENCRYPT_MODE, deviceSecret(true))
        cipher.updateAAD(context)
        val iv = cipher.iv
        check(iv.size == 12)
        val envelope = byteArrayOf(1) + iv + cipher.doFinal(bytes)
        envelope.takeIf { check(context, it) }
    } catch (_: Exception) { null } finally { close() }

    override fun check(context: ByteArray, envelope: ByteArray): Boolean {
        val decoded = decrypt(context, envelope) ?: return false
        return try { input?.contentEquals(decoded) ?: decoded.isNotEmpty() } finally { decoded.fill(0) }
    }

    fun decrypt(context: ByteArray, envelope: ByteArray): ByteArray? = try {
        require(envelope.size in 30..4125 && envelope[0] == 1.toByte())
        val cipher = Cipher.getInstance(AES_GCM)
        cipher.init(Cipher.DECRYPT_MODE, deviceSecret(false), GCMParameterSpec(128, envelope, 1, 12))
        cipher.updateAAD(context)
        cipher.doFinal(envelope, 13, envelope.size - 13)
    } catch (_: Exception) { null }
}
