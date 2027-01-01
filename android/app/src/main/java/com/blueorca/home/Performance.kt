package com.blueorca.home

import android.app.ActivityManager
import android.content.Context
import android.os.SystemClock
import android.util.LruCache
import android.graphics.Bitmap
import kotlinx.coroutines.*

internal enum class Budget(val title: String, val texture: Int, val frameMs: Long,
                          val thumbnail: Int, val cacheMiB: Int, val rows: Int, val idleSeconds: Int) {
    Small("省内存", 1024, 84, 480, 6, 24, 0),
    Medium("均衡", 1024, 63, 720, 12, 40, 15),
    Full("高画质", 2048, 50, 960, 24, 48, 45);

    companion object {
        fun detect(mib: Long, heap: Int, low: Boolean) = when {
            low || heap <= 128 || mib <= 4096 -> Small
            heap <= 256 || mib <= 6144 -> Medium
            else -> Full
        }
    }
}

internal object Performance {
    private val cleanup = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val sessions = java.util.concurrent.CopyOnWriteArraySet<LocalSpeech>()
    fun register(session: LocalSpeech) { sessions.add(session) }
    fun unregister(session: LocalSpeech) { sessions.remove(session) }
    private val cache = object : LruCache<String, Bitmap>(6 * 1024 * 1024) {
        override fun sizeOf(key: String, value: Bitmap) = value.allocationByteCount
    }
    private var epoch = 0L
    var automatic = Budget.Small
        private set
    @Volatile var selected: Budget? = null
        private set
    @Volatile private var lowUntil = 0L
    val current get() = if (SystemClock.elapsedRealtime() < lowUntil) Budget.Small else selected ?: automatic
    val cachedBytes get() = cache.size()

    fun initialize(context: Context) {
        val am = context.getSystemService(ActivityManager::class.java) ?: return
        val info = ActivityManager.MemoryInfo()
        am.getMemoryInfo(info)
        automatic = Budget.detect(info.totalMem / 1048576, am.memoryClass, am.isLowRamDevice)
        val name = context.getSharedPreferences("performance", 0).getString("mode", null)
        selected = Budget.entries.find { it.name == name }
        resize()
    }

    fun choose(context: Context, mode: Budget?) {
        selected = mode
        context.getSharedPreferences("performance", 0).edit().putString("mode", mode?.name).apply()
        trim(false)
    }

    private fun resize() {
        val bytes = current.cacheMiB * 1048576
        if (cache.maxSize() != bytes) cache.resize(bytes)
    }

    @Synchronized fun trim(pressure: Boolean) {
        if (pressure) lowUntil = SystemClock.elapsedRealtime() + 120000L
        epoch++
        cache.evictAll()
        resize()
        sessions.forEach { cleanup.launch { it.releaseIdle() } }
    }

    fun thumbnail(key: String, decode: () -> Bitmap): Bitmap {
        val version = synchronized(this) {
            cache.get(key)?.let { return it }
            epoch
        }
        val bitmap = decode()
        synchronized(this) {
            resize()
            if (epoch == version && bitmap.allocationByteCount <= cache.maxSize()) cache.put(key, bitmap)
        }
        return bitmap
    }
}
