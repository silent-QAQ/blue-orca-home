package com.blueorca.home

import org.json.JSONObject
import java.io.File
import kotlin.math.abs
import kotlin.math.sin

internal interface AvatarMotion {
    val ids: Array<String>
    val lips: List<String>
    fun setAction(next: FishAction?, seconds: Double)
    fun sample(seconds: Double, gyro: FishGyro): FloatArray
}

internal fun FishAction.supported(params: Set<String>): Boolean {
    fun has(vararg ids: String) = ids.any { it in params }
    return when (gesture) {
        "none" -> true
        "blink" -> has("ParamEyeLOpen", "ParamEyeROpen")
        "nod" -> has("ParamAngleY", "ParamAngleY2")
        "shake_head" -> has("ParamAngleX", "ParamAngleX2")
        "look_left", "look_right" -> has("ParamAngleX", "ParamAngleX2", "ParamEyeBallX")
        "tilt" -> has("ParamAngleZ", "ParamAngleZ2")
        "sway" -> has("ParamAngleZ", "ParamAngleZ2", "ParamBodyAngleZ", "ParamBodyAngleX", "ParamBodyAngleY")
        "wave", "hop", "dance", "stretch", "bow", "peek", "dizzy", "nap" ->
            has("ParamBodyAngleZ", "ParamBodyAngleX", "ParamBodyAngleY")
        else -> false
    } && when (face) {
        "none" -> true
        "joy", "comfort", "shy" -> has("ParamEyeLOpen", "ParamEyeROpen", "ParamMouthForm")
        "surprise" -> has("ParamMouthOpenY")
        "smile" -> has("ParamMouthForm", "ParamEyeLSmile", "ParamEyeRSmile")
        "wink" -> has("ParamEyeLOpen")
        "puff" -> has("CheekPuff")
        "tongue" -> has("ParamTongue")
        else -> false
    }
}

// Decode each motion once. Parameter curves may mix linear, cubic and stepped segments.
internal class ModelClip(json: JSONObject, params: Set<String>) {
    val duration = json.getJSONObject("Meta").getDouble("Duration").also { require(it in .05..300.0) }
    private class Curve(val id: String, val data: FloatArray) {
        val starts: IntArray
        init {
            val offsets = mutableListOf<Int>()
            var i = 2
            require(data.size >= 5 && data.all { it.isFinite() })
            while (i < data.size) {
                offsets += i
                require(data[i] in listOf(0f,1f,2f,3f))
                val end = i + if (data[i] == 1f) 7 else 3
                require(end <= data.size && data[end-2] >= data[i-2])
                i = end
            }
            starts = offsets.toIntArray()
        }
        fun value(t: Float): Float {
            val a = data
            var low = 0
            var high = starts.lastIndex
            while (low < high) {
                val mid = (low+high+1)/2
                if (a[starts[mid]-2] <= t) low = mid else high = mid-1
            }
            val i = starts[low]
            val from = a[i-1]
            val to = i + if (a[i] == 1f) 6 else 2
            if (t <= a[i-2]) return from
            if (t >= a[to-1]) return a[to]
            return when (a[i]) {
                0f -> from + (a[to]-from) * (t-a[i-2]) / (a[to-1]-a[i-2])
                2f -> from
                3f -> a[to]
                else -> {
                    fun bezier(x: Float, k: Int): Float {
                        val y = 1-x
                        return y*y*y*a[i-2+k] + 3*y*y*x*a[i+1+k] + 3*y*x*x*a[i+3+k] + x*x*x*a[i+5+k]
                    }
                    var l = 0f; var r = 1f
                    repeat(10) { val m = (l+r)/2; if (bezier(m,0)<t) l=m else r=m }
                    bezier((l+r)/2,1)
                }
            }
        }
    }
    private val curves = json.getJSONArray("Curves").also { require(it.length() <= 512) }.rows { row ->
        val id = row.string("Id")
        if (row.string("Target") != "Parameter" || id !in params) null else {
            val data = row.getJSONArray("Segments")
            Curve(id,FloatArray(data.length()) { data.getDouble(it).toFloat() })
        }
    }.filterNotNull().also { require(it.isNotEmpty()) }
    private var indices: IntArray? = null
    fun apply(ids: Array<String>, out: FloatArray, t: Double, strength: Float) {
        val lookup = indices ?: IntArray(curves.size) { ids.indexOf(curves[it].id) }.also { indices = it }
        curves.forEachIndexed { k, curve ->
            val i = lookup[k]
            if (i >= 0) {
                val start = out[i].takeIf { it.isFinite() } ?: 0f
                out[i] = start + (curve.value(t.toFloat()) - start)*strength
            }
        }
    }
}

internal class ImportedMotion(dir: File, meta: JSONObject) : AvatarMotion {
    private val params = meta.getJSONArray("params").strings().toSet()
    override val ids = params.toTypedArray()
    override val lips = meta.getJSONArray("lips").strings()
    private val out = FloatArray(ids.size)
    private val refs = meta.getJSONObject("clips")
    private val clips = refs.keys().asSequence().associateWith { ModelClip(JSONObject(File(dir,it).readText()),params) }
    private val idle = clips.entries.firstOrNull { refs.getBoolean(it.key) }?.value
    private var action: FishAction? = null
    private var start = 0.0
    override fun setAction(next: FishAction?, seconds: Double) { action = next; start = seconds }
    override fun sample(seconds: Double, gyro: FishGyro): FloatArray {
        out.fill(Float.NaN) // Leave other parameters at this model's own defaults.
        fun set(id: String, v: Float) { val i = ids.indexOf(id); if (i >= 0) out[i] = v }
        val eye = (abs(seconds%4.6-3.2)/.13).coerceAtMost(1.0).toFloat()
        set("ParamEyeLOpen", eye); set("ParamEyeROpen", eye)
        set("ParamBreath", .5f+.5f*sin(seconds*1.6).toFloat())
        set("ParamAngleX", gyro.x+4*sin(seconds*.8).toFloat()); set("ParamAngleY", gyro.y)
        set("ParamEyeBallX", gyro.x/24); set("ParamEyeBallY", gyro.y/20)
        set("ParamBodyAngleX", gyro.x*.36f + 4*sin(seconds*1.05).toFloat())
        set("ParamBodyAngleZ", 3*sin(seconds*.86).toFloat())
        set("ParamBodyAngleY", gyro.y*.3f + 3*sin(seconds*1.6).toFloat())
        idle?.apply(ids,out,seconds%idle.duration,1f)
        action?.let { a ->
            val phase = (seconds-start)*1000/a.duration
            if (phase >= 1) action = null else {
                val clip = clips[a.clip]
                if (clip != null) clip.apply(ids,out,phase*clip.duration,a.strength/100f)
                a.applyTo(ids,out,phase)
            }
        }
        return out
    }
}
