package com.blueorca.home

import android.content.Context
import android.content.SharedPreferences
import android.graphics.BitmapFactory
import android.net.Uri
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.io.InputStream
import java.util.UUID
import java.util.zip.ZipInputStream

internal object AvatarProbe {
    init { System.loadLibrary("orca_live2d") }
    external fun inspect(data: ByteArray, textures: Int): Array<String>?
}

internal const val DEFAULT_AVATAR = "dafeiyu"
internal fun SharedPreferences.avatarId() = getString("avatar", null) ?: DEFAULT_AVATAR
internal fun String.slot(key: String) = if (this == DEFAULT_AVATAR) key else "$key:$this"
internal fun SharedPreferences.slot(key: String) = avatarId().slot(key)
internal fun SharedPreferences.characters() = getStringSet("characters", emptySet()).orEmpty().sorted()
internal fun SharedPreferences.avatarName(id: String) = if (id == DEFAULT_AVATAR) "大肥鱼" else getString(id.slot("name"), null) ?: "自定义角色"
internal fun Context.avatarDir(id: String): File {
    require(UUID.fromString(id).toString() == id)
    return File(filesDir,"avatars/$id")
}
internal fun JSONArray.strings() = List(length()) { getString(it) }
internal fun SharedPreferences.modelActions() = if (avatarId() == DEFAULT_AVATAR) fishDefaults else decodeActions(getString(slot("defaults"), "[]"))

internal fun InputStream.copyBounded(file: File, limit: Long): Long {
    var size = 0L
    val buf = ByteArray(32768)
    file.outputStream().buffered().use { out ->
        while (true) {
            val count = read(buf)
            if (count < 0) break
            size += count
            require(size <= limit) { "文件过大，请精简资源后再导入。" }
            out.write(buf, 0, count)
        }
    }
    return size
}

// Never extract a user-supplied path: ZIP names are lookup keys, not filesystem names.
private fun safeKey(name: String): String {
    val key = name.replace('\\','/').removePrefix("./")
    require(key.length in 1..400 && ':' !in key && key.none { it.isISOControl() } &&
        key.split('/').none { it.isBlank() || it == "." || it == ".." }) { "模型包包含不安全的文件路径。" }
    return key
}
private const val MB = 1024L * 1024
private fun Context.readArchive(uri: Uri, temp: File): Map<String, File> {
    require(uri.scheme == "content")
    val files = mutableMapOf<String, File>()
    var bytes = 0L
    var count = 0
    ZipInputStream(requireNotNull(contentResolver.openInputStream(uri)).buffered()).use { zip ->
        while (true) {
            val entry = zip.nextEntry ?: break
            require(++count <= 512) { "ZIP 最多 512 个条目。" }
            val key = safeKey(entry.name.removeSuffix("/"))
            val file = File(temp,"entry$count")
            bytes += zip.copyBounded(file, minOf(160*MB-bytes, 32*MB))
            if (entry.isDirectory || key.startsWith("__MACOSX/")) continue
            require(files.put(key, file) == null) { "ZIP 内有重名资源。" }
        }
    }
    return files
}

internal fun Context.importAvatar(uri: Uri): String {
    val prefs = livePrefs()
    require(prefs.characters().size < 12) { "最多保留 12 个导入角色，请先移除不用的角色。" }
    val id = UUID.randomUUID().toString()
    val temp = File(cacheDir,"avatar-$id")
    val target = avatarDir(id)
    check(temp.mkdirs())
    var saved = false
    try {
        val files = readArchive(uri,temp)
        val entry = files.keys.singleOrNull { it.endsWith(".model3.json",true) }
            ?: error("请使用只含一个 .model3.json 的 Live2D ZIP。")
        val prefix = entry.substringBeforeLast('/', "").let { if (it.isEmpty()) it else "$it/" }
        fun ref(path: String) = files[prefix+safeKey(path)] ?: error("模型引用了缺失的文件。")
        fun json(file: File): JSONObject {
            require(file.length() in 1..2*MB) { "配置文件超过 2 MiB。" }
            return JSONObject(file.readText().removePrefix("\uFEFF"))
        }
        val model = json(files.getValue(entry))
        val refs = model.getJSONObject("FileReferences")
        val moc = ref(refs.getString("Moc"))
        val textures = refs.getJSONArray("Textures").strings()
        require(moc.length() in 1024..16*MB && textures.size in 1..12) { "模型需在 16 MiB 内，包含 1～12 张贴图。" }
        val info = AvatarProbe.inspect(moc.readBytes(), textures.size)?.toList()
            ?: error("模型损坏或使用了暂不支持的离屏图层。")
        check(target.mkdirs())
        moc.copyTo(File(target,"model.moc3"))
        var pixels = 0L
        var decodedPixels = 0L
        textures.forEachIndexed { i, path ->
            val source = ref(path)
            val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeFile(source.path,options)
            pixels += options.outWidth.toLong() * options.outHeight
            require(options.outMimeType == "image/png" && options.outWidth in 1..4096 && options.outHeight in 1..4096 && pixels <= 64*MB) {
                "请使用不超过 4096×4096 的 PNG 贴图，总计最多 6400 万像素。"
            }
            val bitmap = requireNotNull(decodeVisual(source.path,2048)) { "贴图损坏。" }
            decodedPixels += bitmap.width.toLong() * bitmap.height
            bitmap.recycle()
            require(decodedPixels <= 24*MB) { "角色占用显存过大，请减少贴图。" }
            source.copyTo(File(target,"$i.png"))
        }
        val parameters = info.filter { it.startsWith("P:") }.map { it.drop(2) }.toSet()
        val parts = info.filter { it.startsWith("G:") }.ifEmpty { info.filter { it.startsWith("D:") } }.take(256)
        val labels = JSONObject()
        refs.string("DisplayInfo").takeIf { it.isNotBlank() }?.let { path ->
            json(ref(path)).optJSONArray("Parts")?.rows { part ->
                val key = "G:" + part.string("Id")
                if (key in parts) labels.put(key, part.string("Name").take(32))
            }
        }
        val lip = model.optJSONArray("Groups")?.rows { it }?.firstOrNull { it.string("Name") == "LipSync" }
            ?.optJSONArray("Ids")?.strings().orEmpty().filter { it in parameters }
            .ifEmpty { listOf("ParamMouthOpenY", "PARAM_MOUTH_OPEN_Y", "JawOpen").filter { it in parameters }.take(1) }
        val actions = fishDefaults.filter { it.supported(parameters) }.toMutableList()
        val clips = JSONObject()
        val groups = refs.optJSONObject("Motions") ?: JSONObject()
        var total = 0L
        for (group in groups.keys()) {
            if (actions.size >= MAX_ACTIONS) break
            val items = groups.getJSONArray(group)
            for (index in 0 until items.length()) {
                if (actions.size >= MAX_ACTIONS) break
                val path = items.getJSONObject(index).getString("File")
                val file = ref(path)
                if (file.length() > 2*MB || total + file.length() > 6*MB) continue
                val clip = runCatching { ModelClip(json(file),parameters) }.getOrNull() ?: continue
                val base = path.substringAfterLast('/').substringBefore(".motion3").replace(Regex("[^a-zA-Z0-9_一-龥]"), "_").take(19).ifBlank { "动作" }
                var name = base
                var suffix = 1
                while (actions.any { it.id == name }) name = "${base}_${suffix++}"
                val clipId = "clip${clips.length()}"
                file.copyTo(File(target,clipId))
                total += file.length()
                clips.put(clipId, group.equals("idle",true))
                actions.add(FishAction(name, duration = (clip.duration*1000).toInt().coerceIn(300,6000), clip = clipId))
            }
        }
        val meta = JSONObject().put("textures",textures.size).put("lips",JSONArray(lip)).put("params",JSONArray(parameters))
            .put("clips",clips).put("parts",JSONArray(parts)).put("labels",labels)
        File(target,"model.json").writeText(meta.toString())
        val name = entry.substringAfterLast('/').dropLast(".model3.json".length).take(40).ifBlank { "自定义角色" }
        prefs.edit().putString(id.slot("name"), name).putString(id.slot("defaults"),encodeActions(actions))
            .putStringSet("characters",prefs.characters().toSet()+id).apply()
        saved = true
        return id
    } finally {
        temp.deleteRecursively()
        if (!saved) target.deleteRecursively()
    }
}
