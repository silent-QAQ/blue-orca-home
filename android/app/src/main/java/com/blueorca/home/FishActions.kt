package com.blueorca.home

import android.content.SharedPreferences
import android.hardware.Sensor
import android.hardware.SensorEvent
import android.hardware.SensorEventListener
import android.hardware.SensorManager
import android.os.Handler
import org.json.JSONArray
import org.json.JSONObject
import kotlin.math.*

internal val gestures = linkedMapOf("none" to "不移动", "blink" to "眨眼", "look_left" to "向左看",
    "look_right" to "向右看", "nod" to "点头", "shake_head" to "摇头", "tilt" to "歪头", "sway" to "摇摆", "eat" to "吃饭")
internal val faces = linkedMapOf("none" to "自然", "smile" to "微笑", "wink" to "眨单眼", "stars" to "星星眼",
    "hearts" to "爱心眼", "angry" to "生气", "bubble" to "吐泡泡", "bowl" to "戴钢盆", "puff" to "鼓脸", "tongue" to "吐舌头")
internal val fishDefaults = gestures.keys.drop(1).map { FishAction(it, gesture = it) } +
    faces.keys.drop(1).map { FishAction(it, face = it, duration = 1800) }
internal const val MAX_ACTIONS = 32
internal val trackRanges = mapOf(
    "ParamAngleX" to 30f, "ParamAngleY" to 30f, "ParamAngleZ" to 30f,
    "ParamEyeBallX" to 1f, "ParamEyeBallY" to 1f, "ParamBodyAngleY" to 10f,
    "ParamMouthForm" to 1f, "ParamMouthOpenY" to 1f, "ParamEyeLOpen" to 1f, "ParamEyeROpen" to 1f
)
internal fun JSONObject.motionTracks(): Map<String,List<Float>> {
    val obj = optJSONObject("tracks") ?: return emptyMap()
    require(obj.length() <= 8)
    return obj.keys().asSequence().associateWith { key ->
        val points = obj.getJSONArray(key)
        require(points.length() in 2..24)
        List(points.length()) { points.getDouble(it).toFloat() }
    }
}
internal data class FishAction(val id: String, val gesture: String = "none", val face: String = "none",
    val duration: Int = 950, val strength: Int = 100, val enabled: Boolean = true,
    val clip: String = "", val voices: List<String> = emptyList(),
    val tracks: Map<String,List<Float>> = emptyMap()) {
    fun valid() = id.matches(Regex("[a-zA-Z0-9_一-龥]{1,24}")) && gesture in gestures && face in faces &&
        (clip.isEmpty() || clip.matches(Regex("clip[0-9]{1,2}"))) &&
        (gesture != "none" || face != "none" || clip.isNotEmpty() || tracks.isNotEmpty()) &&
        tracks.size <= 8 && tracks.all { (key, points) -> key in trackRanges && points.size in 2..24 &&
            points.all { it in -1f..1f } } && duration in 300..6000 && strength in 10..100 &&
        voices.size <= 8 && voices.all { it.matches(Regex("[a-f0-9-]{36}")) }
    fun label() = if (id == gesture) gestures.getValue(id) else if (id == face) faces.getValue(id) else id
}
internal fun encodeActions(list: List<FishAction>): String {
    require(list.size <= MAX_ACTIONS && list.all { it.valid() } && list.distinctBy { it.id }.size == list.size)
    return JSONArray(list.map { a -> JSONObject().put("id", a.id).put("gesture", a.gesture).put("face", a.face)
        .put("duration", a.duration).put("strength", a.strength).put("enabled", a.enabled)
        .put("clip", a.clip).put("voices", JSONArray(a.voices)).put("tracks",JSONObject(a.tracks)) }).toString()
}
internal fun decodeActions(raw: String?): List<FishAction> = if (raw == null) fishDefaults else runCatching {
    val rows = JSONArray(raw)
    require(rows.length() <= MAX_ACTIONS)
    List(rows.length()) { i -> with(rows.getJSONObject(i)) { FishAction(getString("id"), getString("gesture"),
        getString("face"), getInt("duration"), getInt("strength"), getBoolean("enabled"),
        optString("clip"), optJSONArray("voices")?.strings().orEmpty(),motionTracks()) } }
        .filter { it.valid() }.distinctBy { it.id }
}.getOrDefault(fishDefaults)
internal fun SharedPreferences.actions() = getString(slot("actions"), null)?.let(::decodeActions) ?: modelActions()
internal fun SharedPreferences.trigger(id: String) {
    edit().putString("active_action", id).putLong("action_nonce", android.os.SystemClock.elapsedRealtimeNanos()).apply()
}

internal val extras = listOf("ParamEyeLOpen", "ParamEyeROpen", "Param80", "Param81", "Param82", "Param83",
    "ParamEyeLSmile", "ParamEyeRSmile", "ParamMouthForm", "ParamMouthOpenY", "Param97", "Param98", "Param94",
    "Param96", "Param89", "CheekPuff", "ParamTongue", "Param100", "Param101", "ParamEyeBallX", "ParamEyeBallY")

internal fun FishAction.applyTo(ids: Array<String>, values: FloatArray, phase: Double) {
    val weight = (minOf(1.0, phase * 6, (1 - phase) * 6) * strength / 100).toFloat()
    val pulse = sin(phase * PI).toFloat() * weight
    val wave = sin(phase * PI * 2).toFloat() * weight
    fun set(id: String, value: Float = weight) {
        val i = ids.indexOf(id).let { if (it < 0 && id.startsWith("ParamAngle")) ids.indexOf(id.removeSuffix("2")) else it }
        if (i >= 0) values[i] = value
    }
    when (gesture) {
        "blink" -> { set("ParamEyeLOpen", 1 - pulse); set("ParamEyeROpen", 1 - pulse) }
        "look_left", "look_right" -> {
            val side = if (gesture == "look_left") -pulse else pulse
            set("ParamAngleX2", side * 22); set("ParamEyeBallX", side)
        }
        "nod" -> set("ParamAngleY2", -wave * 16)
        "shake_head" -> set("ParamAngleX2", sin(phase * PI * 4).toFloat() * weight * 20)
        "tilt" -> set("ParamAngleZ2", pulse * 24)
        "sway" -> { set("ParamAngleZ2", wave * 22); set("ParamBodyAngleY", pulse * 8) }
        "eat" -> { set("Param100"); set("Param101", pulse); set("ParamMouthOpenY", abs(wave)) }
    }
    when (face) {
        "smile" -> { set("ParamEyeLSmile"); set("ParamEyeRSmile"); set("ParamMouthForm"); set("ParamMouthOpenY", weight * .45f) }
        "wink" -> { set("ParamEyeLOpen", 1 - weight); set("ParamMouthForm") }
        "stars" -> set("Param97")
        "hearts" -> set("Param98")
        "angry" -> { set("Param94"); set("Param96") }
        "bubble" -> set("Param96")
        "bowl" -> set("Param89")
        "puff" -> set("CheekPuff")
        "tongue" -> { set("ParamTongue"); set("ParamMouthOpenY") }
    }
    for ((key,points) in tracks) {
        val position = phase.coerceIn(0.0,1.0)*points.lastIndex
        val index = position.toInt().coerceAtMost(points.lastIndex-1)
        val mix = (position-index).toFloat()
        val v = points[index]+(points[index+1]-points[index])*mix
        val target = if (key.startsWith("ParamAngle") && "${key}2" in ids) "${key}2" else key
        val i = ids.indexOf(target)
        if (i < 0) continue
        val base = values[i].takeIf { it.isFinite() } ?: 0f
        values[i] = base + (v*trackRanges.getValue(key)-base)*weight
    }
}

internal class FishGyro(private val manager: SensorManager?, private val handler: Handler) : SensorEventListener {
    private val sensor = manager?.getDefaultSensor(Sensor.TYPE_GYROSCOPE)
    private var listening = false
    private var last = 0L
    var x = 0f; private set
    var y = 0f; private set
    fun listen(enable: Boolean) {
        if (enable == listening || sensor == null || manager == null) return
        if (enable) listening = manager.registerListener(this, sensor, SensorManager.SENSOR_DELAY_GAME, handler)
        else {
            listening = false
            manager.unregisterListener(this)
            last = 0L; x = 0f; y = 0f
        }
    }
    override fun onSensorChanged(event: SensorEvent) {
        if (!listening) return
        val dt = ((event.timestamp - last) / 1e9f).coerceIn(0f, .1f)
        last = event.timestamp
        val decay = exp(-dt * 1.7f)
        x = (x * decay + event.values[1] * dt * 65).coerceIn(-22f, 22f)
        y = (y * decay + event.values[0] * dt * 65).coerceIn(-18f, 18f)
    }
    override fun onAccuracyChanged(sensor: Sensor?, accuracy: Int) = Unit
}
