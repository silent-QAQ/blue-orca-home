package com.blueorca.home

import android.service.wallpaper.WallpaperService
import android.view.SurfaceHolder
import android.os.Handler
import android.os.HandlerThread
import android.content.Context
import android.graphics.PixelFormat

class LiveWallpaperService : WallpaperService() {
    override fun onCreateEngine(): Engine = LiveEngine()

    private inner class LiveEngine : Engine() {
        private val thread = HandlerThread("Live2D-Wallpaper").apply { start() }
        private val worker = Handler(thread.looper)
        private val prefs = getSharedPreferences("live2d", Context.MODE_PRIVATE)
        private var renderer: FishRenderer? = null

        override fun onSurfaceCreated(holder: SurfaceHolder) {
            super.onSurfaceCreated(holder)
            holder.setFormat(PixelFormat.RGBA_8888)
            val current = FishRenderer(this@LiveWallpaperService, worker) {}
            renderer = current
            val visible = isVisible
            val frame = holder.surfaceFrame
            worker.post {
                current.setVisible(visible)
                current.start(holder.surface, frame.width().coerceAtLeast(1), frame.height().coerceAtLeast(1), prefs)
            }
        }

        override fun onSurfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
            super.onSurfaceChanged(holder, format, width, height)
            renderer?.let { current -> worker.post { current.resize(width, height) } }
        }

        override fun onVisibilityChanged(visible: Boolean) {
            super.onVisibilityChanged(visible)
            renderer?.let { current -> worker.post { current.setVisible(visible) } }
        }

        override fun onSurfaceDestroyed(holder: SurfaceHolder) {
            renderer?.let { current -> worker.post { current.close() } }
            renderer = null
            super.onSurfaceDestroyed(holder)
        }

        override fun onDestroy() {
            renderer?.let { current -> worker.post { current.close() } }
            renderer = null
            thread.quitSafely()
            super.onDestroy()
        }
    }
}
