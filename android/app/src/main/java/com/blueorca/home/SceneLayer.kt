package com.blueorca.home

import android.graphics.SurfaceTexture
import android.media.MediaPlayer
import android.opengl.GLES11Ext.GL_TEXTURE_EXTERNAL_OES
import android.opengl.GLES20.*
import android.opengl.GLUtils
import android.opengl.Matrix
import android.os.Handler
import android.view.Surface
import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder

// Owned by the same GL thread/context as the avatar, including in WallpaperService.
internal class SceneLayer(private val worker: Handler, private val error: () -> Unit) {
    private val quad = ByteBuffer.allocateDirect(32).order(ByteOrder.nativeOrder()).asFloatBuffer().apply {
        put(floatArrayOf(-1f,-1f, 1f,-1f, -1f,1f, 1f,1f)); rewind()
    }
    private val matrix = FloatArray(16)
    private var program = 0
    private var transform = 0
    private var crop = 0
    private val texture = IntArray(1)
    private var target = GL_TEXTURE_2D
    private var stream: SurfaceTexture? = null
    private var player: MediaPlayer? = null
    private var ready = false
    private var pending = false
    private var playing = false
    private var hasFrame = false
    private var aspect = 1f

    fun load(path: String, visible: Boolean, overlay: android.graphics.Bitmap? = null) {
        close()
        if (path.isBlank() && overlay == null) return
        val video = File(path).name == Visual.Video.fileName
        target = if (video) GL_TEXTURE_EXTERNAL_OES else GL_TEXTURE_2D
        Matrix.setIdentityM(matrix, 0)
        program = glCreateProgram()
        fun attach(type: Int, source: String) {
            val shader = glCreateShader(type)
            glShaderSource(shader, source)
            glCompileShader(shader)
            glAttachShader(program, shader)
            glDeleteShader(shader)
        }
        attach(GL_VERTEX_SHADER, """
            attribute vec2 pos; varying vec2 uv; uniform mat4 transform; uniform vec2 crop;
            void main(){ gl_Position=vec4(pos,0.,1.);
                uv=(transform*vec4(.5+pos*.5*crop,0.,1.)).xy; }
        """)
        val extension = if (video) "#extension GL_OES_EGL_image_external : require\n" else ""
        val sampler = if (video) "samplerExternalOES" else "sampler2D"
        attach(GL_FRAGMENT_SHADER, "${extension}precision mediump float; varying vec2 uv; uniform $sampler frame; void main(){ gl_FragColor=texture2D(frame,uv); }")
        glBindAttribLocation(program, 0, "pos")
        glLinkProgram(program)
        val linked = IntArray(1)
        glGetProgramiv(program, GL_LINK_STATUS, linked, 0)
        check(linked[0] == GL_TRUE)
        transform = glGetUniformLocation(program, "transform")
        crop = glGetUniformLocation(program, "crop")
        glGenTextures(1, texture, 0)
        glBindTexture(target, texture[0])
        glTexParameteri(target, GL_TEXTURE_MIN_FILTER, GL_LINEAR)
        glTexParameteri(target, GL_TEXTURE_MAG_FILTER, GL_LINEAR)
        glTexParameteri(target, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE)
        glTexParameteri(target, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE)
        if (!video) {
            val image = overlay ?: requireNotNull(decodeVisual(path, Performance.current.texture))
            try {
                aspect = image.width.toFloat() / image.height
                GLUtils.texImage2D(target, 0, image, 0)
                check(glGetError() == GL_NO_ERROR)
                hasFrame = true
            } finally { image.recycle() }
            return
        }
        val frames = SurfaceTexture(texture[0])
        stream = frames
        frames.setOnFrameAvailableListener({ if (it === stream) pending = true }, worker)
        val media = MediaPlayer()
        player = media
        playing = visible
        File(path).inputStream().use { media.setDataSource(it.fd) }
        val output = Surface(frames)
        try { media.setSurface(output) } finally { output.release() }
        media.setVolume(0f, 0f)
        media.isLooping = true
        media.setOnVideoSizeChangedListener { source, w, h -> if (source === player && w > 0 && h > 0) aspect = w.toFloat() / h }
        media.setOnErrorListener { source, _, _ -> if (source === player) error(); true }
        media.setOnPreparedListener { source ->
            if (source === player) {
                ready = true
                setVisible(playing)
            }
        }
        media.prepareAsync()
    }

    fun setVisible(visible: Boolean) {
        playing = visible
        val media = player ?: return
        if (ready) try {
            if (visible) media.start() else if (media.isPlaying) media.pause()
        } catch (_: IllegalStateException) { error() }
    }

    fun draw(w: Int, h: Int, flipX: Boolean, flipY: Boolean, x: Int = 0, y: Int = 0, overlay: Boolean = false) {
        glViewport(x, y, w, h)
        if (!overlay) glClear(GL_COLOR_BUFFER_BIT)
        if (pending) {
            pending = false
            stream?.updateTexImage()
            stream?.getTransformMatrix(matrix)
            hasFrame = true
        }
        if (!hasFrame) return
        glDisable(GL_STENCIL_TEST)
        glUseProgram(program)
        glBindTexture(target, texture[0])
        glUniformMatrix4fv(transform, 1, false, matrix, 0)
        val ratio = w.toFloat() / h / aspect
        // Bitmap rows start at the top. SurfaceTexture already converts from GL
        // coordinates to the producer's orientation in getTransformMatrix().
        val xSign = if (flipX) -1f else 1f
        val ySign = if ((stream == null) xor flipY) -1f else 1f
        glUniform2f(crop, xSign * minOf(1f, ratio), ySign * minOf(1f, 1f / ratio))
        glDisableVertexAttribArray(1)
        glEnableVertexAttribArray(0)
        glVertexAttribPointer(0, 2, GL_FLOAT, false, 0, quad)
        glDrawArrays(GL_TRIANGLE_STRIP, 0, 4)
        glEnableVertexAttribArray(1)
    }

    fun close() {
        ready = false
        hasFrame = false
        pending = false
        player?.release()
        player = null
        stream?.release()
        stream = null
        if (texture[0] != 0) glDeleteTextures(1, texture, 0)
        texture[0] = 0
        if (program != 0) glDeleteProgram(program)
        program = 0
    }
}
