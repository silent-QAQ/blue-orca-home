package com.blueorca.home

import android.app.KeyguardManager
import android.content.Context
import android.graphics.*
import android.os.SystemClock
import android.text.Layout
import android.text.StaticLayout
import android.text.TextPaint
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlin.math.roundToInt

internal object AvatarBubble {
    class Message(val text: String, val start: Long = SystemClock.elapsedRealtime())
    val current = MutableStateFlow<Message?>(null)
    private val handler = android.os.Handler(android.os.Looper.getMainLooper())
    private val expire = Runnable { current.value = null }
    private var deadline = 0L
    private val wallpapers = java.util.concurrent.ConcurrentHashMap.newKeySet<Any>()
    val wallpaperVisible get() = wallpapers.isNotEmpty()
    fun visibility(owner: Any, visible: Boolean) { if (visible) wallpapers.add(owner) else wallpapers.remove(owner) }
    fun clear() {
        handler.removeCallbacks(expire)
        deadline = 0L
        current.value = null
    }
    fun schedule(message: Message, pages: Int) {
        handler.post {
            if (current.value !== message) return@post
            val until = message.start + pages * 5000L
            if (until <= deadline) return@post
            deadline = until
            handler.removeCallbacks(expire)
            handler.postDelayed(expire,(until-SystemClock.elapsedRealtime()).coerceAtLeast(0))
        }
    }
    fun show(content: String) {
        val text = replyPlainText(content).replace(Regex("""\[\[(?:voice|img|live2d):[^\n]*?]]"""), "").trim()
        clear()
        if (text.isNotBlank()) {
            current.value = Message(text.take(32768))
            // Discard an unseen reply if neither surface ever starts measuring it.
            handler.postDelayed(expire,60000L)
        }
    }
}

// Both surfaces use elapsed time, not a repeating timer that restarts when a surface resumes.
internal class BubbleLayout(val message: AvatarBubble.Message, val w: Int, val h: Int, density: Float) {
    private val unit = minOf(density, w/160f, h/250f).coerceAtLeast(.1f)
    private val pad = (12*unit).roundToInt()
    private val paint = TextPaint(Paint.ANTI_ALIAS_FLAG).apply { textSize = unit*15; color = Color.rgb(19,56,76) }
    private val lines = StaticLayout.Builder.obtain(message.text,0,message.text.length,paint,
        (minOf(w*.89f,360*unit).toInt()-2*pad).coerceAtLeast(1))
        .setIncludePad(false).setLineSpacing(2*unit,1f).setBreakStrategy(Layout.BREAK_STRATEGY_SIMPLE).build()
    init { AvatarBubble.schedule(message,(lines.lineCount+3)/4) }
    val firstLine: Int get() = ((SystemClock.elapsedRealtime()-message.start)/5000).toInt()*4
    val expired get() = firstLine >= lines.lineCount
    fun pageHeight(first: Int) = (lines.getLineBottom(minOf(first+4,lines.lineCount)-1) -
        lines.getLineTop(first) + pad*1.5f + 10*unit).roundToInt().coerceAtLeast(1)
    fun bitmap(first: Int): Bitmap {
        val end = minOf(first+4,lines.lineCount)
        val top = lines.getLineTop(first)
        val textHeight = lines.getLineBottom(end-1)-top
        val width = ((first until end).maxOf { lines.getLineWidth(it) }.toInt()+2*pad+2).coerceIn(1,lines.width+2*pad+2)
        val bottom = textHeight+pad*1.5f
        val bmp = Bitmap.createBitmap(width, pageHeight(first),Bitmap.Config.ARGB_8888)
        val c = Canvas(bmp)
        val panel = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Color.rgb(247,253,255) }
        val mid = width/2f
        val path = Path().apply {
            moveTo(mid-8*unit,bottom-2*unit); lineTo(mid,bottom+7*unit); lineTo(mid+8*unit,bottom-2*unit); close()
        }
        c.drawPath(path,panel)
        c.drawRoundRect(0f,0f,width.toFloat(),bottom,15*unit,15*unit,panel)
        panel.style = Paint.Style.STROKE; panel.strokeWidth = unit; panel.color = Color.rgb(137,202,215)
        c.drawRoundRect(unit/2,unit/2,width-unit/2,bottom-unit/2,15*unit,15*unit,panel)
        c.translate(pad.toFloat()-(first until end).minOf { lines.getLineLeft(it) },pad*.75f-top)
        c.clipRect(0,top,lines.width,top+textHeight)
        lines.draw(c)
        return bmp
    }
}

@Composable
internal fun AvatarChatBubble() {
    val message = AvatarBubble.current.collectAsState().value ?: return
    val context = LocalContext.current
    if (!context.livePrefs().getBoolean("enabled",true)) return
    BoxWithConstraints(Modifier.fillMaxSize(), contentAlignment = Alignment.TopCenter) {
        val density = LocalDensity.current.density
        val layout = remember(message,constraints,density) { BubbleLayout(message,constraints.maxWidth,constraints.maxHeight,density) }
        var frame by remember(layout) { mutableStateOf<Bitmap?>(null) }
        LaunchedEffect(layout) {
            while (true) {
                val line = layout.firstLine
                if (layout.expired) break
                frame = layout.bitmap(line)
                delay((message.start+(line/4+1)*5000L-SystemClock.elapsedRealtime()).coerceAtLeast(1))
            }
            frame = null
        }
        frame?.let {
            val margin = maxHeight*.018f
            val top = if (context.livePrefs().avatarId() == DEFAULT_AVATAR)
                maxOf(margin, maxHeight*.5f - maxWidth*.61f - with(LocalDensity.current){it.height.toDp()}) else margin
            Image(it.asImageBitmap(), "角色回复", Modifier.padding(top = top))
        }
    }
}

internal class BubbleOverlay(context: Context, worker: android.os.Handler, private val wallpaper: Boolean) {
    private val keyguard = context.getSystemService(KeyguardManager::class.java)
    private val density = context.resources.displayMetrics.density
    private val layer = SceneLayer(worker) {}
    private var layout: BubbleLayout? = null
    private var line = -1
    private var width = 0
    private var height = 0
    private var top = 0
    fun prepare(w: Int, h: Int, builtin: Boolean): Int {
        val message = AvatarBubble.current.value
        if (message == null || w < 80 || h < 100 || (wallpaper && keyguard?.isKeyguardLocked == true)) {
            if (layout != null) close()
            return 0
        }
        val page = layout?.takeIf { it.message === message && it.w == w && it.h == h }
            ?: BubbleLayout(message,w,h,density).also { layout=it; line = -1 }
        val next = page.firstLine
        if (page.expired) {
            if (line != -1) { layer.close(); line = -1 }
            return 0
        }
        if (line != next) {
            line = next
            height = page.pageHeight(line)
            if (wallpaper) {
                val bmp = page.bitmap(line)
                width = bmp.width
                layer.load("",true,bmp)
            }
        }
        val margin = if (wallpaper) minOf((38*density).toInt(),h/10) else (h*.018f).toInt()
        top = if (builtin) maxOf(margin,(h*.5f-w*.61f-height).toInt()) else margin
        return if (top == margin) (top+height).coerceAtMost(h/2) else 0
    }
    fun draw(w: Int, h: Int) {
        if (wallpaper && line >= 0) layer.draw(width,height,false,false,(w-width)/2,h-top-height,true)
    }
    fun close() { layer.close(); layout=null; line = -1 }
}
