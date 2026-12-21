package com.blueorca.home

import com.blueorca.home.ffi.version
import kotlinx.coroutines.CancellationException

internal sealed interface CoreStatus {
    data object Loading : CoreStatus
    data object Failed : CoreStatus
    data class Ready(val version: String, val storage: com.blueorca.home.ffi.StorageStatus? = null) : CoreStatus
    data class StorageFailed(val needsUpgrade: Boolean) : CoreStatus
}

internal fun initializeHome(directory: String): CoreStatus {
    val core = readCoreStatus()
    if (core !is CoreStatus.Ready) return core
    return try {
        core.copy(storage = com.blueorca.home.ffi.initializeStorage(directory))
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: com.blueorca.home.ffi.StorageException.UpgradeRequired) {
        CoreStatus.StorageFailed(true)
    } catch (_: LinkageError) {
        CoreStatus.Failed
    } catch (_: Exception) {
        CoreStatus.StorageFailed(false)
    }
}

internal fun readCoreStatus(read: () -> String = ::version): CoreStatus = try {
    val version = read()
    if (version.isBlank()) CoreStatus.Failed else CoreStatus.Ready(version)
} catch (cancelled: CancellationException) {
    throw cancelled
} catch (_: LinkageError) {
    // JNA may fail before the first Rust call if the device cannot load a library.
    CoreStatus.Failed
} catch (_: Exception) {
    CoreStatus.Failed
}
