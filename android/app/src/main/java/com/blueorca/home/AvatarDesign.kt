package com.blueorca.home

import android.content.Context
import android.content.SharedPreferences
import android.media.MediaMetadataRetriever
import kotlinx.coroutines.*
import org.json.JSONObject
import java.io.File
import java.io.InputStream
import java.util.UUID

// Mesh IDs refer to the bundled model only. Imported characters use their own part IDs.
private val fishPieces = linkedMapOf(
    "dress" to ("裙摆" to listOf(66,83)), "bib" to ("围裙" to listOf(65)),
    "shirt" to ("上衣" to listOf(61,84)), "band" to ("发箍" to listOf(78)),
    "hair" to ("头发" to listOf(14,15,16,18,17,50,51,80,81)), "tail" to ("尾巴" to listOf(82)),
    "ribbon" to ("蝴蝶结" to listOf(73))
)
internal val fabrics = linkedMapOf("original" to "原样", "#76D8C6" to "薄荷", "#FF9DBB" to "樱花",
    "#AFA3FB" to "暮紫", "#F9C76B" to "蜂蜜", "#579CE7" to "海蓝", "#415078" to "靛青",
    "stripe:#55B9BE" to "海盐条纹", "stripe:#EF7899" to "草莓条纹", "hide" to "隐藏")
internal val outfits = linkedMapOf("原装" to AvatarOutfit(),
    "海风" to AvatarOutfit(mapOf("dress" to "stripe:#55B9BE", "shirt" to "#76D8C6", "band" to "#76D8C6", "ribbon" to "#F9C76B")),
    "莓果" to AvatarOutfit(mapOf("dress" to "#EF7899", "bib" to "stripe:#FF9DBB", "band" to "#FF9DBB", "tail" to "#AFA3FB")),
    "夜航" to AvatarOutfit(mapOf("dress" to "#AFA3FB", "bib" to "hide", "band" to "hide", "hair" to "#415078")))

internal fun Context.patchFile(key: String): File {
    require(key.matches(Regex("png:[a-f0-9-]{36}")))
    return File(filesDir,"avatar-fabrics/${key.drop(4)}.png")
}
internal data class AvatarOutfit(val pieces: Map<String,String> = emptyMap(), val bowl: Boolean = false) {
    fun encode() = JSONObject().put("pieces",JSONObject(pieces)).put("bowl",bowl).toString()
    fun patches() = pieces.values.filter { it.startsWith("png:") }.distinct()
    fun meshColors(patches: List<String>): Map<String,Int> = buildMap {
        pieces.forEach { (id,value) ->
            val dye = when (value) {
                "original" -> 0
                "hide" -> -1
                else -> if (value.startsWith("png:")) patches.indexOf(value).let { if (it < 0) 0 else -2-it }
                    else (if (value.startsWith("stripe:")) 0x2000000 else 0x1000000) + value.substringAfter('#').toInt(16)
            }
            val meshes = fishPieces[id]?.second
            if (meshes == null) put(id,dye) else for (i in meshes) put("D:ArtMesh$i",dye)
        }
    }
    companion object {
        fun read(raw: String, local: Boolean = true): AvatarOutfit {
            val obj = JSONObject(raw)
            val pieces = obj.optJSONObject("pieces") ?: JSONObject()
            val values = pieces.keys().asSequence().associateWith { pieces.getString(it) }
            require(values.size <= 64 && values.values.all { it == "original" || it == "hide" ||
                (local && it.matches(Regex("png:[a-f0-9-]{36}"))) || it.matches(Regex("(stripe:)?#[0-9a-fA-F]{6}")) }) { "未知的面料或颜色。" }
            return AvatarOutfit(values,obj.optBoolean("bowl"))
        }
    }
}
internal fun SharedPreferences.outfit() = AvatarOutfit.read(getString(slot("outfit"),null) ?: "{}")
internal data class AvatarCatalog(val parts: Map<String,String>, val defaults: List<FishAction>, val lips: Boolean,
    val tracks: Set<String> = trackRanges.keys)
internal fun Context.catalog(id: String): AvatarCatalog {
    if (id == DEFAULT_AVATAR) return AvatarCatalog(fishPieces.mapValues { it.value.first },fishDefaults,true)
    val meta = JSONObject(avatarDir(id).resolve("model.json").readText())
    val labels = meta.getJSONObject("labels")
    val parts = meta.getJSONArray("parts").strings().associateWith { labels.string(it).ifBlank { it.drop(2) } }
    val params = meta.getJSONArray("params").strings().toSet()
    return AvatarCatalog(parts,decodeActions(livePrefs().getString(id.slot("defaults"),"[]")),meta.getJSONArray("lips").length()>0,
        trackRanges.keys.filter { it in params || "${it}2" in params }.toSet())
}

internal fun Context.saveClip(input: InputStream): String {
    val id = UUID.randomUUID().toString()
    val target = voiceFile(id)
    input.use { source ->
        val used = target.parentFile?.listFiles()?.sumOf { it.length() } ?: 0L
        require(used < 128L*1024*1024) { "动作配音已占用 128 MiB，请先移除不用的配音。" }
        replaceVisual(target,source,8L*1024*1024) { file ->
            val retriever = MediaMetadataRetriever()
            try {
                retriever.setDataSource(file.path)
                val duration = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_DURATION)?.toLongOrNull() ?: 0L
                require(duration in 1L..30000L && retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_HAS_AUDIO)=="yes") { "请选择 30 秒内的语音。" }
            } finally { retriever.release() }
        }
    }
    return id
}
internal suspend fun Context.createClip(open: () -> InputStream): String {
    var created: String? = null
    try {
        return withContext(Dispatchers.IO) { saveClip(open()).also { created = it } }
    } catch (e: CancellationException) {
        created?.let { voiceFile(it).delete() }
        throw e
    }
}
internal suspend fun Context.synthesizeClip(line: String): String {
    val path = (applicationContext as OrcaApplication).home.path
    val model = ChatSnapshot(mediaRequest(path,chatRequest("snapshot")),emptyList()).bound("tts")
        ?: error("请先在模型中心绑定文字转语音模型。")
    val audio = mediaRequest(path,chatRequest("media_tts","purpose" to "tts","model_id" to model.id,"text" to line))
    val opened = mediaRequest(path,chatRequest("media_open","id" to audio.getString("id")))
    require(opened.getString("mime").startsWith("audio/"))
    return createClip { File(path,opened.getString("id")).inputStream() }
}

// Pure v1 draft API: no paths, executable code, network or automatic changes from model output.
internal data class AvatarDesign(val outfit: AvatarOutfit?, val action: FishAction?, val lines: List<String>)
internal object AvatarDesignApi {
    fun prompt(catalog: AvatarCatalog, goal: String): String {
        val moves = (catalog.defaults.map { it.gesture } + "none").distinct()
        val expressions = (catalog.defaults.map { it.face } + "none").distinct()
        return """请为当前 Live2D 角色设计：$goal
只返回一个 JSON 对象，无代码围栏。api=1，outfit 和 action 至少一个。示例结构：
{"api":1,"outfit":{"pieces":{"部位ID":"stripe:#FF9DBB"}},"action":{"id":"迎接","gesture":"nod","face":"smile","duration":1600,"strength":85,"lines":["回来啦！","等你好久了。"]}}
部位ID仅限 ${JSONObject(catalog.parts.entries.take(64).associate { it.toPair() })}。只改相关部位，值可为 #RRGGBB、stripe:#RRGGBB、hide、original。gesture 仅限 $moves，face 仅限 $expressions。id 用1至24个汉字、字母、数字或下划线；duration 为300至6000毫秒，strength 为10至100；lines 为0至5句随机配音，每句最多60字。
可以自行编排动作：在 action 中加 tracks 对象，例如 "tracks":{"ParamAngleX":[0,-0.5,0.8,0]}，键仅限 ${catalog.tracks}，最多8条轨道，每条2至24个等间隔关键帧，数值在-1到1之间，开闭参数用0到1。没有 tracks 时 gesture 和 face 不可都为 none。"""
    }
    fun parse(raw: String, catalog: AvatarCatalog, base: AvatarOutfit): AvatarDesign {
        require(raw.length in 1..12000) { "设计稿长度无效。" }
        val obj = JSONObject(raw.trim().removePrefix("```json").removePrefix("```").removeSuffix("```").trim())
        require(obj.getInt("api") == 1) { "仅支持版本 1 的设计稿。" }
        val style = obj.optJSONObject("outfit")?.let {
            val draft = AvatarOutfit.read(it.toString(),local=false)
            require(draft.pieces.isNotEmpty() && draft.pieces.keys.all { k -> k in catalog.parts }) { "设计稿包含角色没有的部位。" }
            val pieces = (base.pieces + draft.pieces).filterValues { v -> v != "original" }
            require(pieces.size <= 64)
            base.copy(pieces = pieces)
        }
        val motion = obj.optJSONObject("action")
        val lines = motion?.optJSONArray("lines")?.strings().orEmpty().distinct()
        require(lines.size <= 5 && lines.all { it.isNotBlank() && it.length <= 60 && it.none(Char::isISOControl) }) { "配音最多 5 句，每句最多 60 字。" }
        val action = motion?.let { m ->
            FishAction(m.getString("id"),m.optString("gesture","none"),m.optString("face","none"),m.optInt("duration",1200),m.optInt("strength",100),tracks=m.motionTracks()).also { a ->
                require(a.valid() && a.tracks.keys.all { it in catalog.tracks } && (a.gesture == "none" || catalog.defaults.any { it.gesture == a.gesture }) &&
                    (a.face == "none" || catalog.defaults.any { it.face == a.face })) { "角色不支持此动作或动作参数超出范围。" }
            }
        }
        require(style != null || action != null) { "未找到时装或动作设计。" }
        return AvatarDesign(style,action,lines)
    }
}
