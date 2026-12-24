package com.blueorca.home

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Matrix
import android.media.ExifInterface
import android.media.MediaMetadataRetriever
import android.net.Uri
import java.io.File
import java.io.InputStream
import java.nio.file.Files
import java.nio.file.StandardCopyOption

internal enum class Visual(val fileName: String, val limitMiB: Int) {
    Image("background-image", 16), Video("background-video", 256), Ball("ball-image", 16)
}

// Never truncate the currently displayed asset, even when a content provider stops mid-copy.
internal fun replaceVisual(target: File, input: InputStream, limit: Long, validate: (File) -> Unit) {
    val dir = requireNotNull(target.parentFile)
    check(dir.isDirectory || dir.mkdirs() || dir.isDirectory)
    val temp = File.createTempFile("import-", ".tmp", dir)
    try {
        temp.outputStream().use { out ->
            val buffer = ByteArray(32768)
            var size = 0L
            while (true) {
                val n = input.read(buffer)
                if (n < 0) break
                size += n
                require(size <= limit) { "文件不能超过 ${limit / 1048576} MiB" }
                out.write(buffer, 0, n)
            }
            require(size > 0) { "文件为空" }
        }
        validate(temp)
        Files.move(temp.toPath(), target.toPath(), StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
    } finally { temp.delete() }
}

internal fun decodeVisual(path: String, max: Int): Bitmap? {
    val opts = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeFile(path, opts)
    if (opts.outWidth !in 1..65535 || opts.outHeight !in 1..65535) return null
    opts.inJustDecodeBounds = false
    opts.inSampleSize = 1
    while (maxOf(opts.outWidth, opts.outHeight) > max * opts.inSampleSize) opts.inSampleSize *= 2
    val bitmap = BitmapFactory.decodeFile(path, opts) ?: return null
    val orientation = runCatching { ExifInterface(path).getAttributeInt(ExifInterface.TAG_ORIENTATION, 1) }.getOrDefault(1)
    val transform = Matrix()
    when (orientation) {
        ExifInterface.ORIENTATION_FLIP_HORIZONTAL -> transform.setScale(-1f, 1f)
        ExifInterface.ORIENTATION_ROTATE_180 -> transform.setRotate(180f)
        ExifInterface.ORIENTATION_FLIP_VERTICAL -> transform.setScale(1f, -1f)
        ExifInterface.ORIENTATION_TRANSPOSE -> { transform.setRotate(90f); transform.postScale(-1f, 1f) }
        ExifInterface.ORIENTATION_ROTATE_90 -> transform.setRotate(90f)
        ExifInterface.ORIENTATION_TRANSVERSE -> { transform.setRotate(-90f); transform.postScale(-1f, 1f) }
        ExifInterface.ORIENTATION_ROTATE_270 -> transform.setRotate(-90f)
        else -> return bitmap
    }
    return Bitmap.createBitmap(bitmap, 0, 0, bitmap.width, bitmap.height, transform, true)
        .also { if (it !== bitmap) bitmap.recycle() }
}

internal fun Context.livePrefs() = getSharedPreferences("live2d", Context.MODE_PRIVATE)
internal fun Context.visualFile(kind: Visual) = File(filesDir, "live2d/${kind.fileName}")

internal fun Context.importVisual(uri: Uri, kind: Visual) {
    require(uri.scheme == "content") { "请从系统文件选择器导入" }
    val target = visualFile(kind)
    requireNotNull(contentResolver.openInputStream(uri)) { "无法打开所选文件" }.use { input ->
        replaceVisual(target, input, kind.limitMiB * 1048576L) { file ->
            if (kind == Visual.Video) {
                val reader = MediaMetadataRetriever()
                try {
                    file.inputStream().use { reader.setDataSource(it.fd) }
                    require(reader.extractMetadata(MediaMetadataRetriever.METADATA_KEY_HAS_VIDEO) == "yes") { "没有视频画面" }
                    val w = reader.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_WIDTH)?.toIntOrNull() ?: 0
                    val h = reader.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_HEIGHT)?.toIntOrNull() ?: 0
                    require(w > 0 && h > 0 && w.toLong() * h <= 3840L * 2160) { "请选择 4K 以内的视频" }
                    val frame = if (android.os.Build.VERSION.SDK_INT >= 27)
                        reader.getScaledFrameAtTime(0, MediaMetadataRetriever.OPTION_CLOSEST_SYNC, 256, 256)
                    else reader.frameAtTime
                    requireNotNull(frame) {
                        "无法解码，请选择 H.264 格式的 MP4"
                    }.recycle()
                } finally { reader.release() }
            } else requireNotNull(decodeVisual(file.path, 256)) { "无法识别图片" }.recycle()
        }
    }
    val prefs = livePrefs()
    if (kind == Visual.Ball) prefs.edit().putLong("ball_revision", System.nanoTime()).apply()
    else {
        prefs.edit().putString("background_path", target.path).putLong("background_revision", System.nanoTime()).apply()
        visualFile(if (kind == Visual.Video) Visual.Image else Visual.Video).delete()
    }
}
