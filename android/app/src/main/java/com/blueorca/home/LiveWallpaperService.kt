package com.blueorca.home

import android.service.wallpaper.WallpaperService
import android.view.SurfaceHolder
import android.view.MotionEvent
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
        private val touch = FishTouch()
        private var startX = 0f
        private var startY = 0f
        private var tracking = false

        override fun onCreate(surfaceHolder: SurfaceHolder) {
            super.onCreate(surfaceHolder)
            setTouchEventsEnabled(true)
            if (!isPreview) FishReactions.attach(this@LiveWallpaperService,this)
        }

        override fun onTouchEvent(event: MotionEvent) {
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> { startX = event.x; startY = event.y; tracking = isVisible }
                MotionEvent.ACTION_CANCEL, MotionEvent.ACTION_POINTER_DOWN -> tracking = false
                MotionEvent.ACTION_UP -> if (tracking && isVisible) {
                    tracking = false
                    val frame = surfaceHolder.surfaceFrame
                    touch.play(prefs, touch.gesture(frame.width(), frame.height(), startX, startY,
                        event.x - startX, event.y - startY, event.eventTime, event.eventTime - event.downTime))
                }
            }
        }

        override fun onSurfaceCreated(holder: SurfaceHolder) {
            super.onSurfaceCreated(holder)
            holder.setFormat(PixelFormat.RGBA_8888)
            val current = FishRenderer(this@LiveWallpaperService, worker, wallpaper = true) {}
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
            AvatarBubble.visibility(this,visible)
            FishReactions.refresh()
            if (!visible) tracking = false
            renderer?.let { current -> worker.post { current.setVisible(visible) } }
        }

        override fun onSurfaceDestroyed(holder: SurfaceHolder) {
            renderer?.let { current -> worker.post { current.close() } }
            renderer = null
            super.onSurfaceDestroyed(holder)
        }

        override fun onDestroy() {
            FishReactions.detach(this)
            AvatarBubble.visibility(this,false)
            renderer?.let { current -> worker.post { current.close() } }
            renderer = null
            thread.quitSafely()
            super.onDestroy()
        }
    }
}
