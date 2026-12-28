package com.blueorca.home

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.Button
import androidx.compose.material3.FilterChip
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import org.json.JSONArray
import org.json.JSONObject

@Composable
internal fun FrontierAppearancePanel(data: JSONObject, busy: Boolean,
    upload: (ByteArray, (String) -> Unit) -> Unit, publish: (JSONObject) -> Unit) {
    val context = LocalContext.current
    val version = data.getLong("appearance_version")
    val manifest = data.optJSONObject("appearance")
    val assets = remember(version) { mutableStateListOf<String>().apply {
        addAll(manifest?.rows("images").orEmpty().map { it.getString("asset_id") })
    } }
    var draft by remember(version) { mutableStateOf(manifest?.toString(2).orEmpty()) }
    var error by remember(version) { mutableStateOf("") }
    var advanced by remember { mutableStateOf(false) }
    fun template(): String {
        val images = JSONArray()
        val frames = JSONArray()
        for ((index, asset) in assets.withIndex()) {
            val id = "sprite${index + 1}"
            images.put(townData("id" to id, "asset_id" to asset))
            frames.put(townData("image" to id, "duration_ms" to 180))
        }
        val states = JSONArray().put(townData("id" to "idle", "frames" to frames, "loop" to true))
        return townData("entry" to "idle", "images" to images, "states" to states, "transitions" to JSONArray()).toString(2)
    }
    var drawing by remember(version) { mutableStateOf(false) }
    var replaceAt by remember(version) { mutableStateOf<Int?>(null) }
    val canUpload = assets.size < 10 || replaceAt != null
    fun uploadFrame(bytes: ByteArray, complete: () -> Unit = {}) {
        error = ""
        val index = replaceAt
        val old = runCatching { JSONObject(draft) }.getOrNull()
        if (draft.isNotBlank() && old == null) {
            error = "请先修正状态机清单。"
            advanced = true
            return
        }
        val images = old?.optJSONArray("images")
        if (index != null && (index !in assets.indices || images?.optJSONObject(index)?.optString("asset_id") != assets[index])) {
            error = "手动编辑后的清单顺序已改变，请先发布清单再替换。"
            return
        }
        if (index == null && (assets.size >= 10 || (images?.length() ?: 0) >= 10)) {
            error = "已达 10 张上限，请先选择需要替换的贴图。"
            return
        }
        upload(bytes) { id ->
            if (index != null && old != null && images != null) {
                assets[index] = id
                images.getJSONObject(index).put("asset_id", id)
                draft = old.toString(2)
                replaceAt = null
            } else {
                assets.add(id)
                if (old == null) draft = template() else {
                    val updated = images ?: JSONArray().also { old.put("images", it) }
                    updated.put(townData("id" to "sprite_${id.take(8)}", "asset_id" to id))
                    draft = old.toString(2)
                }
            }
            complete()
        }
    }
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.GetContent()) { uri ->
        if (uri != null && !busy && canUpload) {
            val png = runCatching { context.contentResolver.openInputStream(uri)?.use(::readTownSprite)
                ?.takeIf { decodeSprite(it) != null } ?: error("请选择有效的 32×32 PNG") }
            png.onSuccess { bytes -> uploadFrame(bytes)
            }.onFailure { error = it.message ?: "无法读取贴图" }
        }
    }
    Text(if (manifest == null) "角色形象 · 默认" else "角色形象 · 自定义")
    if (!data.optBoolean("uploads")) Text("此服务器暂未开启自定义贴图上传。")
    else {
        Text("32×32 PNG · 最多 10 张 · 已选 ${assets.size} 张")
        if (assets.isNotEmpty()) TownRow {
            FilterChip(replaceAt == null, { replaceAt = null }, { Text("新增贴图") }, enabled = !busy && assets.size < 10)
            for (index in assets.indices) FilterChip(replaceAt == index, { replaceAt = index },
                { Text("替换第 ${index + 1} 张") }, enabled = !busy)
        }
        TownRow {
            Button({ pick.launch("image/png") }, enabled = !busy && canUpload) { Text("导入贴图") }
            Button({ drawing = !drawing }, enabled = !busy && (drawing || canUpload)) {
                Text(if (drawing) "收起画板" else "绘制贴图")
            }
            TextButton({ advanced = !advanced }) { Text(if (advanced) "收起状态机" else "编辑状态机") }
            if (manifest != null) TextButton({ publish(townData("default" to true)) }, enabled = !busy) { Text("恢复默认") }
        }
        if (drawing) FrontierSpriteEditor(busy) { bytes -> uploadFrame(bytes) { drawing = false } }
        if (advanced) {
            Text("可编辑入口、帧时长、镜像和状态连线。新加贴图可在帧里引用。")
            TextButton({ draft = template(); error = "" }, enabled = !busy && assets.isNotEmpty()) { Text("使用全部贴图生成待机动画") }
            OutlinedTextField(draft, { draft = it }, Modifier.fillMaxWidth(), label = { Text("状态机清单（JSON）") },
                minLines = 6, maxLines = 15, enabled = !busy)
        }
        Button({
            val args = runCatching { JSONObject(draft) }.getOrNull()
            if (args == null) { error = "状态机清单不是有效 JSON"; advanced = true }
            else { error = ""; publish(args) }
        }, enabled = !busy && draft.isNotBlank()) { Text("发布角色形象") }
    }
    if (error.isNotBlank()) Text(error)
}

internal data class FrontierSpriteFrame(val image: androidx.compose.ui.graphics.ImageBitmap, val mirror: Boolean)

@Composable
internal fun frontierSpriteFrame(base: String, resident: String, token: String, state: JSONObject, self: GridPoint,
    fetch: suspend (String) -> ByteArray): FrontierSpriteFrame? {
    val appearance = state.optJSONObject("appearance") ?: return null
    val raw = appearance.toString()
    val machine = remember(raw) { JSONObject(raw) }
    val version = state.getLong("appearance_version")
    val images = remember(base, resident, version, raw) { mutableStateMapOf<String, androidx.compose.ui.graphics.ImageBitmap>() }
    val latestFetch by rememberUpdatedState(fetch)
    LaunchedEffect(images, token, raw) {
        for (image in machine.rows("images").take(10)) {
            val id = image.getString("id")
            if (id in images) continue
            try {
                val pixels = decodeSprite(latestFetch(image.getString("asset_id")))
                if (pixels != null) images[id] = pixels.asImageBitmap()
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (_: Exception) {
                // Keep the default sprite when a published asset is unavailable.
            }
        }
    }
    val states = remember(raw) { machine.rows("states").associateBy { it.getString("id") } }
    val links = remember(raw) { machine.rows("transitions").sortedByDescending { it.optInt("priority") } }
    var node by remember(raw, resident, base) { mutableStateOf(machine.getString("entry")) }
    var entered by remember(raw, resident, base) { mutableLongStateOf(android.os.SystemClock.elapsedRealtime()) }
    var clock by remember(raw, resident, base) { mutableLongStateOf(entered) }
    var previous by remember(raw, resident, base) { mutableStateOf(self) }
    val working = state.optJSONObject("work") != null
    fun event(vararg names: String) {
        val next = links.firstOrNull { it.optString("from") == node && it.optString("when") in names } ?: return
        node = next.getString("to")
        entered = android.os.SystemClock.elapsedRealtime()
    }
    LaunchedEffect(raw, self) {
        val old = previous
        previous = self
        val dx = self.x - old.x
        val dy = self.y - old.y
        if (kotlin.math.abs(dx) + kotlin.math.abs(dy) == 1) {
            event("moving", when { dx < 0 -> "west"; dx > 0 -> "east"; dy < 0 -> "north"; else -> "south" })
            kotlinx.coroutines.delay(750)
            event("stopped")
        } else if (old != self) event("stopped")
    }
    LaunchedEffect(raw, working) { if (working) event("working") else event("finished") }
    LaunchedEffect(raw, resident, base) {
        while (true) {
            clock = android.os.SystemClock.elapsedRealtime()
            val timer = links.firstOrNull { it.optString("from") == node && it.optString("when") == "timer" &&
                clock - entered >= it.optLong("after_ms") }
            if (timer != null) {
                node = timer.getString("to")
                entered = clock
            }
            kotlinx.coroutines.delay(35)
        }
    }
    val current = states[node] ?: return null
    val frames = current.rows("frames")
    if (frames.isEmpty()) return null
    val total = frames.sumOf { it.getLong("duration_ms") }
    if (total <= 0) return null
    val elapsed = (clock - entered).coerceAtLeast(0)
    var remainder = if (current.optBoolean("loop")) elapsed % total else elapsed.coerceAtMost(total - 1)
    val frame = frames.firstOrNull { candidate ->
        val duration = candidate.getLong("duration_ms")
        if (remainder < duration) true else { remainder -= duration; false }
    } ?: return null
    return images[frame.getString("image")]?.let { FrontierSpriteFrame(it, frame.optBoolean("mirror_x")) }
}
