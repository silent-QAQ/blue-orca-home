package com.blueorca.home

import android.content.Context
import android.graphics.BitmapFactory
import ai.onnxruntime.*
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.FloatBuffer
import kotlin.math.*

internal enum class Expression(val reaction: String?) {
    Angry("comfort"), Disgust("comfort"), Fear("comfort"), Happy("joy"), Neutral(null), Sad("comfort"), Surprise("surprise")
}

internal fun classifyExpression(scores: FloatArray): Expression? {
    if (scores.size!=7 || scores.any { !it.isFinite() }) return null
    val best = scores.indices.maxBy { scores[it] }
    val confidence = 1.0 / scores.sumOf { exp((it-scores[best]).toDouble()) }
    return Expression.entries[best].takeIf { confidence >= .70 }
}

// One confident smile or surprise is enough. Require two consecutive samples for comfort.
internal class MoodGate {
    private var previous: String? = null
    private var last: String? = null
    private var lastTime = -180000L
    fun observe(expression: Expression?, now: Long): String? {
        val id = expression?.reaction
        val repeated = previous == id
        previous = id
        if (id == null || (id=="comfort" && !repeated) || now-lastTime < (if (id==last) 180000 else 30000)) return null
        last = id; lastTime = now
        return id
    }
}

// The reference points and RGB normalization follow OpenCV Zoo's Progressive Teacher model.
internal fun alignment(points: FloatArray): DoubleArray? {
    val ref = doubleArrayOf(38.2946,51.6963,73.5318,51.5014,56.0252,71.7366,41.5493,92.3655,70.7299,92.2041)
    if (points.size != 10 || points.any { !it.isFinite() }) return null
    val x=(0..4).map { points[it*2] }.average(); val y=(0..4).map { points[it*2+1] }.average()
    val u=(0..4).map { ref[it*2] }.average(); val v=(0..4).map { ref[it*2+1] }.average()
    var a=0.0; var b=0.0; var norm=0.0
    for (i in 0..8 step 2) {
        val dx=points[i]-x; val dy=points[i+1]-y
        a+=dx*(ref[i]-u)+dy*(ref[i+1]-v)
        b+=dx*(ref[i+1]-v)-dy*(ref[i]-u)
        norm+=dx*dx+dy*dy
    }
    if (norm<1) return null
    a/=norm; b/=norm
    return doubleArrayOf(a,-b,u-a*x+b*y,b,a,v-b*x-a*y)
}

// Decode a single in-memory JPEG, rotate to upright without mirroring and discard the pixels.
internal fun LocalExpression.infer(jpeg: ByteArray, rotation: Int): Expression? {
    val bitmap=BitmapFactory.decodeByteArray(jpeg,0,jpeg.size,BitmapFactory.Options().apply { inMutable=true }) ?: return null
    try {
        val w=bitmap.width; val h=bitmap.height
        val pixels=IntArray(w*h)
        try {
            bitmap.getPixels(pixels,0,w,0,0,w,h)
            return analyze(pixels,w,h,rotation)
        } finally { pixels.fill(0) }
    } finally { bitmap.eraseColor(0); bitmap.recycle() }
}

internal class LocalExpression(load: (String)->ByteArray) : AutoCloseable {
    constructor(context: Context): this({ name -> context.assets.open("companion/$name.onnx").use { it.readBytes() } })
    private val env=OrtEnvironment.getEnvironment().apply { setTelemetry(false) }
    private fun session(model: ByteArray) = OrtSession.SessionOptions().use {
        it.setSessionLogLevel(OrtLoggingLevel.ORT_LOGGING_LEVEL_ERROR)
        it.setIntraOpNumThreads(2); it.setInterOpNumThreads(1)
        it.setCPUArenaAllocator(false); it.setMemoryPatternOptimization(false)
        env.createSession(model,it)
    }
    private val detector=session(load("yunet"))
    private val classifier=try { session(load("fer")) } catch (e: Throwable) { detector.close(); throw e }
    override fun close() { try { classifier.close() } finally { detector.close() } }

    // Reuse a CPU buffer per session, and clear it even if inference is interrupted.
    private val input=ByteBuffer.allocateDirect(3*320*320*4).order(ByteOrder.nativeOrder()).asFloatBuffer()
    private fun <T> run(model: OrtSession, size: Int, name: String, fill: (FloatBuffer)->Unit, read: (OrtSession.Result)->T): T {
        val length=size*size*3
        input.clear(); input.limit(length)
        try {
            fill(input)
            return OnnxTensor.createTensor(env,input,longArrayOf(1,3,size.toLong(),size.toLong())).use { tensor ->
                model.run(mapOf(name to tensor)).use(read)
            }
        } finally {
            input.clear()
            for (i in 0 until length) input.put(i,0f)
        }
    }
    private data class Face(val x: Float,val y: Float,val w: Float,val h: Float,val score: Float,val points: FloatArray) {
        fun overlaps(other: Face): Boolean {
            val width=(min(x+w,other.x+other.w)-max(x,other.x)).coerceAtLeast(0f)
            val height=(min(y+h,other.y+other.h)-max(y,other.y)).coerceAtLeast(0f)
            val intersection=width*height
            return intersection > .3f*(w*h+other.w*other.h-intersection)
        }
    }
    // YuNet returns the same face at several scales. Keep only a single cluster.
    private fun singleFace(result: OrtSession.Result): Face? {
        val faces=mutableListOf<Face>()
        fun values(key: String)=(result.get(key).get() as OnnxTensor).floatBuffer
        for (stride in intArrayOf(8,16,32)) {
            val cls=values("cls_$stride"); val obj=values("obj_$stride")
            val boxes=values("bbox_$stride"); val landmarks=values("kps_$stride")
            val cols=320/stride
            for (i in 0 until cols*cols) {
                val score=sqrt(cls[i].coerceIn(0f,1f)*obj[i].coerceIn(0f,1f))
                if (!score.isFinite() || score<.74f) continue
                val col=i%cols; val row=i/cols
                val w=exp(boxes[i*4+2])*stride; val h=exp(boxes[i*4+3])*stride
                val x=(col+boxes[4*i])*stride-w/2; val y=(row+boxes[4*i+1])*stride-h/2
                val points=FloatArray(10) { (landmarks[i*10+it]+if (it%2==0) col else row)*stride }
                faces+=Face(x,y,w,h,score,points)
            }
        }
        val best=faces.maxByOrNull { it.score } ?: return null
        return best.takeIf { it.score>=.84f && min(it.w,it.h)>=40 && faces.all(best::overlaps) }
    }

    fun analyze(pixels: IntArray, w: Int, h: Int, rotation: Int): Expression? {
        val width=if (rotation%180==0) w else h
        val height=if (rotation%180==0) h else w
        val scale=max(width,height)/320f
        fun pixel(x: Int, y: Int): Int {
            if (x !in 0 until width || y !in 0 until height) return 0
            return pixels[when(rotation) {
                90 -> (h-1-x)*w+y
                180 -> pixels.lastIndex-y*w-x
                270 -> x*w+(w-1-y)
                else -> y*w+x
            }]
        }
        val face=run(detector,320,"input",{ data ->
            // Aspect-preserving letterbox, BGR in [0,255].
            for (y in 0 until 320) for (x in 0 until 320) {
                val rgb=pixel((x*scale).toInt(),(y*scale).toInt())
                val i=y*320+x
                data.put(i,(rgb and 255).toFloat())
                data.put(i+102400,((rgb ushr 8) and 255).toFloat())
                data.put(i+204800,((rgb ushr 16) and 255).toFloat())
            }
        },::singleFace) ?: return null
        val m=alignment(FloatArray(10) { face.points[it]*scale }) ?: return null
        val det=m[0]*m[0]+m[3]*m[3]
        if (det<1e-8) return null
        // Inverse warp from the reference face to the original frame, RGB in [-1,1].
        return run(classifier,112,"data",{ data ->
            for (y in 0 until 112) for (x in 0 until 112) {
                val dx=x-m[2]; val dy=y-m[5]
                val rgb=pixel(((m[0]*dx+m[3]*dy)/det).roundToInt(),((m[0]*dy-m[3]*dx)/det).roundToInt())
                val i=y*112+x
                data.put(i,((rgb ushr 16) and 255)/127.5f-1)
                data.put(i+12544,((rgb ushr 8) and 255)/127.5f-1)
                data.put(i+25088,(rgb and 255)/127.5f-1)
            }
        }) { result ->
            val scores=FloatArray(7)
            (result[0] as OnnxTensor).floatBuffer.get(scores)
            classifyExpression(scores)
        }
    }
}
