package com.blueorca.home

import android.app.KeyguardManager
import android.content.*
import android.hardware.*
import android.os.*
import android.media.AudioManager
import kotlin.math.*

private val lines = mapOf(
    "greet" to listOf("欢迎回来！我在这儿呢。", "嗨，又见面啦！", "你来啦，今天过得怎么样？"),
    "dizzy" to listOf("哎呀，转晕啦，快扶我一下。", "别摇啦，小鱼要晕船啦！"),
    "hop" to listOf("好耶，跳起来！", "哇，太棒啦！"),
    "dance" to listOf("跟我一起摇摆吧！", "左一下，右一下！"),
    "stretch" to listOf("伸个懒腰，放松一下吧。", "一起活动一下肩膀吧。"),
    "bow" to listOf("谢谢你呀！", "请多关照啦！"),
    "peek" to listOf("咦，在看什么呢？", "让我也瞧瞧嘛。"),
    "comfort" to listOf("我在呢，慢慢来。", "累了就歇一会儿吧。"),
    "nap" to listOf("陪你眯一小会儿。", "轻轻闭上眼睛，休息一下吧。"),
    "joy" to listOf("你的笑容好有感染力呀！", "嘿嘿，我也好开心！"),
    "surprise" to listOf("哇，发生什么啦？", "咦，真的吗？"),
    "shy" to listOf("哎呀，有点不好意思啦。"),
    "wink" to listOf("嘘，这是我们的小秘密。", "被你发现啦！"),
    "hearts" to listOf("送你一颗小心心！", "最喜欢你啦！"),
    "stars" to listOf("哇，好厉害呀！", "再讲一点嘛！"),
    "spinning" to listOf("天哪，眼前都是小星星！"),
    "sway" to listOf("摸摸我的小尾巴！", "嘿嘿，好痒呀！"),
    "eat" to listOf("开饭啦！", "真好吃呀！"),
    "power" to listOf("充上电啦，元气满满！", "能量补给中！"),
    "low" to listOf("电量不多了，记得充电呀。"),
    "nod" to listOf("嗯嗯，我在听。", "好呀，就这么办！"),
    "shake_head" to listOf("不对不对，再想想嘛。"),
    "tilt" to listOf("怎么啦？", "让我想一想。"),
    "smile" to listOf("见到你真开心！", "今天也一起加油吧！"),
    "puff" to listOf("哼，我变成河豚啦！"),
    "angry" to listOf("哼，小鱼也是有脾气的。"),
    "tongue" to listOf("略略略，逗你玩儿呢。"),
    "bubble" to listOf("咕噜咕噜，吐个泡泡。"),
    "bowl" to listOf("头盔戴好，出发啦！")
)
internal fun FishAction.voiceKey() = when (id) {
    "wave" -> "greet"
    "look_left", "look_right" -> "peek"
    "blink" -> null
    else -> id.takeIf { it in lines }
}
internal fun FishAction.builtinCount() = lines[voiceKey()]?.size ?: 0
internal class FishLine(val asset: String, val text: String) {
    suspend fun play(app: Context) {
        app.assets.openFd("live2d/voice/$asset.wav").use { playSpeechFile(null,it) }
    }
}
internal fun fishLine(key: String?): FishLine? {
    val options = lines[key] ?: return null
    val index = options.indices.random()
    return FishLine("$key$index", options[index])
}

// Count strong reversals, not acceleration samples. A single jolt or steady tilt isn't a shake.
internal class ShakePattern {
    private var last = -2000L
    private var flips = 0
    private var previous = 0f
    private var axis = 0
    fun sample(t: Long, x: Float, y: Float, z: Float): Boolean {
        if (t-last < 75) return false
        if (t-last > 450) {
            flips = 0; previous = 0f
            axis = if (abs(x)>=max(abs(y),abs(z))) 0 else if (abs(y)>abs(z)) 1 else 2
        }
        val v = when(axis) { 0 -> x; 1 -> y; else -> z }
        if (abs(v)<8f || v*previous>0) return false
        last = t
        if (previous != 0f) flips++
        previous = v
        if (flips < 4) return false
        last = t+600; flips=0; previous=0f
        return true
    }
}
internal fun Context.awake() = getSystemService(PowerManager::class.java)?.isInteractive == true &&
    getSystemService(KeyguardManager::class.java)?.isKeyguardLocked == false

// Automatic reactions are ephemeral: never write camera inferences or a replayable event to preferences.
internal object FishReactions : SensorEventListener, SharedPreferences.OnSharedPreferenceChangeListener {
    class Event(val action: FishAction, val avatar: String, val time: Long)
    @Volatile var latest: Event? = null
        private set
    private lateinit var app: Context
    private val prefs get() = app.livePrefs()
    private val owners = mutableSetOf<Any>()
    private fun visible() = owners.any { when (it) {
        is FloatingBall -> it.isShown()
        is android.service.wallpaper.WallpaperService.Engine -> it.isVisible
        is FishView -> it.isShown
        else -> false
    } }
    fun refresh() { if (owners.isNotEmpty()) sensors() }
    private val main = Handler(Looper.getMainLooper())
    private var lastGreeting = -60000L
    private var lastShake = -12000L
    private var shake = ShakePattern()
    private var gravity: FloatArray? = null
    private var listening = false
    private var nextIdle = 0L
    private val idle = object : Runnable {
        override fun run() {
            if (owners.isEmpty()) return
            if (SystemClock.elapsedRealtime() >= nextIdle && prefs.getBoolean("fish_idle",true) && (AvatarBubble.wallpaperVisible || owners.any { it is FishView })) {
                react(listOf("peek","stretch","nap","tilt","sway","bow").random(), silent=true)
            }
            scheduleIdle()
        }
    }
    private fun scheduleIdle() {
        main.removeCallbacks(idle)
        main.postDelayed(idle,(24000L..48000L).random())
    }
    private val hello = Runnable {
        val now = SystemClock.elapsedRealtime()
        if (owners.isNotEmpty() && prefs.getBoolean("fish_wake",true) && now-lastGreeting>=45000 && react("wave")) lastGreeting=now
    }
    fun clearReaction() {
        latest=null
        owners.filterIsInstance<FloatingBall>().forEach { it.clearReaction() }
        AvatarSound.characterChanged()
    }
    private val receiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            when(intent.action) {
                Intent.ACTION_SCREEN_OFF -> { main.removeCallbacks(hello); clearReaction() }
                Intent.ACTION_USER_PRESENT, Intent.ACTION_SCREEN_ON -> {
                    main.removeCallbacks(hello); main.postDelayed(hello,450)
                }
                Intent.ACTION_POWER_CONNECTED -> if (prefs.getBoolean("fish_power",true)) react("hop","power")
                Intent.ACTION_BATTERY_LOW -> if (prefs.getBoolean("fish_power",true)) react("nap","low")
            }
            sensors()
        }
    }
    fun attach(context: Context, owner: Any) {
        if (!owners.add(owner)) return
        if (owners.size!=1) { sensors(); return }
        app=context.applicationContext
        prefs.registerOnSharedPreferenceChangeListener(this)
        app.registerReceiver(receiver, IntentFilter().apply {
            addAction(Intent.ACTION_SCREEN_ON); addAction(Intent.ACTION_SCREEN_OFF); addAction(Intent.ACTION_USER_PRESENT)
            addAction(Intent.ACTION_POWER_CONNECTED); addAction(Intent.ACTION_BATTERY_LOW)
        })
        sensors(); scheduleIdle()
    }
    fun detach(owner: Any) {
        if (!owners.remove(owner)) return
        if (owners.isNotEmpty()) { sensors(); return }
        app.unregisterReceiver(receiver); prefs.unregisterOnSharedPreferenceChangeListener(this)
        main.removeCallbacks(hello); main.removeCallbacks(idle); latest=null; sensors()
    }
    override fun onSharedPreferenceChanged(p: SharedPreferences, key: String?) {
        when(key) {
            "fish_shake" -> sensors()
            "avatar", "action_nonce" -> { latest=null; nextIdle=SystemClock.elapsedRealtime()+12000 }
        }
    }
    private fun sensors() {
        val manager=app.getSystemService(SensorManager::class.java) ?: return
        val enable=visible() && app.awake() && prefs.getBoolean("fish_shake",true)
        if (listening==enable) return
        if (!enable) { manager.unregisterListener(this); listening=false; return }
        val sensor=manager.getDefaultSensor(Sensor.TYPE_LINEAR_ACCELERATION) ?: manager.getDefaultSensor(Sensor.TYPE_ACCELEROMETER) ?: return
        gravity=null; shake=ShakePattern()
        listening=manager.registerListener(this,sensor,SensorManager.SENSOR_DELAY_GAME,main)
    }
    override fun onAccuracyChanged(sensor: Sensor?, accuracy: Int) = Unit
    override fun onSensorChanged(event: SensorEvent) {
        if (!listening) return
        val v=event.values
        val g=gravity ?: (if (event.sensor.type==Sensor.TYPE_ACCELEROMETER) v.clone() else FloatArray(3)).also { gravity=it }
        if (event.sensor.type==Sensor.TYPE_ACCELEROMETER) for(i in 0..2) g[i]+=.1f*(v[i]-g[i])
        val t=event.timestamp/1000000
        if (t-lastShake>10000 && shake.sample(t,v[0]-g[0],v[1]-g[1],v[2]-g[2]) && react("dizzy")) lastShake=t
    }
    fun react(id: String, voice: String?=null, silent: Boolean=false): Boolean {
        if (!visible() || !app.awake() || BallVoiceService.running || PhoneAssistantService.connected?.controlling==true) return false
        val now=SystemClock.elapsedRealtime()
        val recent=(SystemClock.elapsedRealtimeNanos()-prefs.getLong("action_nonce",0))/1000000
        if (recent in 0..2000 || (now-(latest?.time ?: -5000)<2200 && id!="dizzy")) return false
        val avatar=prefs.avatarId()
        val actions=prefs.actions()
        val a=actions.find { it.id==id } ?: if (avatar!=DEFAULT_AVATAR) actions.find { it.id=="smile" || it.id=="nod" } else null
        if (a==null || !a.enabled) return false
        nextIdle=now+20000
        latest=Event(a,avatar,now)
        if (!silent) {
            val line=if (a.voices.isEmpty() && avatar==DEFAULT_AVATAR) fishLine(voice ?: id.takeIf { it in lines } ?: a.voiceKey()) else null
            owners.filterIsInstance<FloatingBall>().firstOrNull()?.let { ball ->
                if (line!=null && prefs.getBoolean("fish_captions",true)) ball.subtitle(line.text,3200)
                ball.react(a.duration)
            }
            if (app.getSystemService(AudioManager::class.java)?.ringerMode==AudioManager.RINGER_MODE_NORMAL) AvatarSound.effect(app,a,line)
        }
        return true
    }
}
