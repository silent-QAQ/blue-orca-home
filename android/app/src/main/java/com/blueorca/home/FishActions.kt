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
    "look_right" to "向右看", "nod" to "点头", "shake_head" to "摇头", "tilt" to "歪头",
    "sway" to "摇摆", "eat" to "吃饭", "wave" to "挥手", "hop" to "跳一下",
    "dance" to "全身舞蹈", "stretch" to "伸懒腰", "bow" to "鞠躬", "peek" to "探身张望",
    "dizzy" to "头晕", "nap" to "打瞌睡")
internal val faces = linkedMapOf("none" to "自然", "smile" to "微笑", "wink" to "眨单眼", "stars" to "星星眼",
    "hearts" to "爱心眼", "angry" to "生气", "bubble" to "吐泡泡", "bowl" to "戴钢盆", "puff" to "鼓脸", "tongue" to "吐舌头",
    "joy" to "笑弯眼", "surprise" to "惊讶", "shy" to "害羞", "spinning" to "眼冒金星", "comfort" to "温柔安慰")
private val newMoves = listOf(
    FishAction("wave", "wave", "smile", 2350), FishAction("dizzy", "dizzy", "spinning", 3200),
    FishAction("hop", "hop", "joy", 1750), FishAction("dance", "dance", "stars", 3200),
    FishAction("stretch", "stretch", "none", 2900), FishAction("bow", "bow", "smile", 1900),
    FishAction("peek", "peek", "none", 2100), FishAction("nap", "nap", "none", 3400),
    FishAction("joy", "sway", "joy", 2200), FishAction("surprise", "tilt", "surprise", 1700),
    FishAction("shy", "tilt", "shy", 2100), FishAction("spinning", "shake_head", "spinning", 2000),
    FishAction("comfort", "nod", "comfort", 2600))
internal val fishDefaults = gestures.keys.drop(1).take(8).map { FishAction(it, gesture = it) } +
    faces.keys.drop(1).take(9).map { FishAction(it, face = it, duration = 1800) } + newMoves
internal const val MAX_ACTIONS = 48
internal val trackRanges = mapOf(
    "ParamAngleX" to 30f, "ParamAngleY" to 30f, "ParamAngleZ" to 30f,
    "ParamEyeBallX" to 1f, "ParamEyeBallY" to 1f, "ParamBodyAngleY" to 10f,
    "ParamMouthForm" to 1f, "ParamMouthOpenY" to 1f, "ParamEyeLOpen" to 1f, "ParamEyeROpen" to 1f,
    "ParamBodyAngleX" to 30f, "ParamBodyAngleZ" to 30f,
    "ParamBodyAngleY3" to 30f, "ParamBodyAngleXX" to 30f, "ParamBodyAngleZ2" to 30f,
    "Param48" to 10f, "Param49" to 10f, "Param50" to 10f, "Param60" to 10f,
    "Param61" to 10f, "Param62" to 10f, "Param76" to 10f, "Param77" to 10f,
    "Param78" to 10f, "Param79" to 10f, "Param80" to 1f, "Param81" to 1f,
    "Param82" to 1f, "Param83" to 1f, "Param84" to 10f, "Param85" to 10f,
    "Param86" to 10f, "Param87" to 10f, "Param88" to 10f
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
// Upgrade only once so later deletions stay deleted.
internal fun SharedPreferences.upgradeFishMoves() {
    if (getBoolean("full_body_v1", false)) return
    val edit = edit().putBoolean("full_body_v1", true)
    getString("actions", null)?.let { raw ->
        val saved = decodeActions(raw)
        edit.putString("actions", encodeActions(saved + newMoves.filter { a -> saved.none { it.id == a.id } }.take(MAX_ACTIONS-saved.size)))
    }
    edit.apply()
}
internal fun SharedPreferences.actions() = getString(slot("actions"), null)?.let(::decodeActions) ?: modelActions()
internal fun SharedPreferences.trigger(id: String) {
    edit().putString("active_action", id).putLong("action_nonce", android.os.SystemClock.elapsedRealtimeNanos()).apply()
}

private val tailIds = listOf("Param80", "Param81", "Param82", "Param83")
internal val extras = listOf("ParamEyeLOpen", "ParamEyeROpen", "Param80", "Param81", "Param82", "Param83",
    "ParamEyeLSmile", "ParamEyeRSmile", "ParamMouthForm", "ParamMouthOpenY", "Param97", "Param98", "Param94",
    "Param96", "Param89", "CheekPuff", "ParamTongue", "Param100", "Param101", "ParamEyeBallX", "ParamEyeBallY",
    "ParamBrowLForm", "ParamBrowRForm", "Param", "Param2", "Param3", "Param4", "Param5") +
    trackRanges.keys.filter { it.startsWith("ParamBody") && it != "ParamBodyAngleY" || it.matches(Regex("Param[0-9]+")) && it !in tailIds } +
    // Reserved renderer channels. Keep these last, in sync with live2d.c.
    listOf("@leftArm", "@rightArm", "@stride", "@lift")

internal fun FishAction.applyTo(ids: Array<String>, values: FloatArray, phase: Double) {
    val weight = (minOf(1.0, phase * 6, (1 - phase) * 6) * strength / 100).toFloat()
    val pulse = sin(phase * PI).toFloat() * weight
    val wave = sin(phase * PI * 2).toFloat() * weight
    fun set(id: String, value: Float = weight) {
        val i = ids.indexOf(id).let { if (it < 0 && id.startsWith("ParamAngle")) ids.indexOf(id.removeSuffix("2")) else it }
        if (i >= 0) values[i] = value
    }
    fun add(id: String, delta: Float) {
        val i = ids.indexOf(id)
        if (i >= 0) values[i] = values[i].let { if (it.isFinite()) it else 0f } + delta
    }
    val beat = sin(phase * PI * 4).toFloat() * weight
    val bounce = abs(beat)
    fun pose(turn: Float, rise: Float, lean: Float, left: Float, right: Float, step: Float, lift: Float) {
        add("ParamBodyAngleX", turn); add("ParamBodyAngleY", rise); add("ParamBodyAngleZ", lean)
        if (ids.lastOrNull() != "@lift") return
        add("ParamBodyAngleXX", turn * .65f); add("ParamBodyAngleY3", rise * .7f)
        add("ParamBodyAngleZ2", -lean * .85f)
        set("@leftArm", left); set("@rightArm", right); set("@stride", step); set("@lift", lift)
        val swing = (lean + turn) / 30f
        for (j in 0..3) {
            val lag = sin(phase*PI*4 - j*.52).toFloat() * weight
            add(tailIds[j], .38f*lag - swing*.23f)
            add("Param${76+j}", -4f*swing + 1.6f*lag)
            add("Param${84+j}", 4f*swing + 1.8f*lag + 7f*step)
        }
        add("Param88", 3f*beat); add("Param49", 4f*beat); add("Param62", -4f*beat)
    }
    when (gesture) {
        "blink" -> { set("ParamEyeLOpen", 1 - pulse); set("ParamEyeROpen", 1 - pulse) }
        "look_left", "look_right" -> {
            val side = if (gesture == "look_left") -pulse else pulse
            set("ParamAngleX2", side * 22); set("ParamEyeBallX", side); add("ParamBodyAngleX", side * 11)
        }
        "nod" -> { set("ParamAngleY2", -wave * 16); add("ParamBodyAngleY", -wave*7) }
        "shake_head" -> { set("ParamAngleX2", beat*20); add("ParamBodyAngleX", beat*9) }
        "tilt" -> { set("ParamAngleZ2", pulse * 19); add("ParamBodyAngleZ", pulse*8) }
        "sway" -> {
            pose(14*wave, 6*pulse, 15*wave, .22f*wave, -.22f*wave, .09f*wave, 0f)
            set("ParamAngleZ2", wave*9)
        }
        "eat" -> { set("Param100"); set("Param101", pulse); set("ParamMouthOpenY", abs(wave)); add("ParamBodyAngleY", -6*bounce) }
        "wave" -> {
            pose(-10*pulse, 6*bounce, 8*wave, .12f*pulse, 1.2f*weight + .27f*sin(phase*PI*8).toFloat()*weight, .07f*wave, .008f*bounce)
            set("ParamAngleZ2", -10*pulse)
        }
        "hop" -> {
            val up = wave*wave
            pose(9*wave, 14*up-6*bounce, 6*wave, .66f*up, .66f*up, .18f*wave, .075f*up)
            set("ParamAngleY2", -12*beat)
        }
        "dance" -> pose(16*beat, 9*bounce, 15*beat, .5f*(weight+beat), .5f*(weight-beat), .21f*beat, .025f*bounce)
        "stretch" -> {
            pose(8*wave, 17*pulse, 9*wave, 1.21f*pulse, 1.21f*pulse, 0f, .018f*pulse)
            set("ParamAngleY2", 18*pulse); set("ParamEyeLOpen", 1-pulse); set("ParamEyeROpen", 1-pulse)
        }
        "bow" -> {
            pose(0f, -22*pulse, 4*wave, -.14f*pulse, -.14f*pulse, 0f, -.016f*pulse)
            set("ParamAngleY2", -24*pulse)
        }
        "peek" -> { pose(21*wave, 4*beat, -13*wave, .16f*pulse, .16f*pulse, .12f*wave, 0f); set("ParamAngleX2", 19*wave) }
        "dizzy" -> {
            val wobble = sin(phase*PI*6).toFloat()*weight
            pose(16*wave, -10*bounce, 19*wobble, .5f*weight+.42f*beat, .5f*weight-.42f*beat, -.16f*wobble, 0f)
            set("ParamAngleZ2", 18*beat); set("ParamAngleX2", 15*wobble)
        }
        "nap" -> {
            pose(0f, -14*pulse, -9*pulse, -.1f*pulse, -.1f*pulse, 0f, -.012f*pulse)
            set("ParamAngleY2", -19*pulse+5*beat); set("ParamEyeLOpen", 1-weight); set("ParamEyeROpen", 1-weight)
        }
    }
    when (face) {
        "joy" -> {
            set("ParamEyeLOpen", 1-weight); set("ParamEyeROpen", 1-weight)
            set("ParamEyeLSmile"); set("ParamEyeRSmile"); set("ParamMouthForm"); set("ParamMouthOpenY", .65f*weight)
        }
        "surprise" -> { set("ParamMouthOpenY", .92f*weight); set("ParamBrowLForm"); set("ParamBrowRForm"); set("ParamAngleY2", 17*pulse) }
        "shy" -> { set("ParamEyeLOpen", 1-.55f*weight); set("ParamEyeROpen", 1-.55f*weight); set("ParamMouthForm"); set("ParamAngleY2", -17*pulse) }
        "spinning" -> {
            set("Param97"); set("ParamEyeBallX", beat); set("ParamEyeBallY", cos(phase*PI*4).toFloat()*weight)
            set("ParamMouthForm", -weight); set("ParamMouthOpenY", .48f*weight)
        }
        "comfort" -> { set("ParamEyeLOpen", 1-.35f*weight); set("ParamEyeROpen", 1-.35f*weight); set("ParamMouthForm", weight*.7f); set("ParamAngleZ2", -12*pulse) }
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
