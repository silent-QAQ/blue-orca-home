package com.blueorca.home

// Keep the regular app free of the preview's WebSocket dependency.
@Suppress("UNUSED_PARAMETER")
internal suspend fun listenTown(base: String, token: String, social: Boolean, changed: () -> Unit) = Unit
