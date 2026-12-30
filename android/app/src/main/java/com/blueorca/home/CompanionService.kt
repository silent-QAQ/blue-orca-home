package com.blueorca.home

import android.Manifest
import android.app.*
import android.content.*
import android.content.pm.PackageManager
import android.graphics.ImageFormat
import android.hardware.camera2.*
import android.media.ImageReader
import android.os.*
import android.provider.Settings
import android.view.WindowManager
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.*
import kotlin.math.abs

internal const val CAMERA_INTERVAL = "companion_seconds"
private const val CHANNEL = "companion_camera"
private const val NOTICE = 708
private fun Context.cameraAllowed() = checkSelfPermission(Manifest.permission.CAMERA)==PackageManager.PERMISSION_GRANTED
private fun Context.hasBall() = (applicationContext as OrcaApplication).home.service?.voiceBall()!=null && Settings.canDrawOverlays(this)

class CompanionActivity : ComponentActivity() {
    private var issue by mutableStateOf("")
    private var pending = 0
    private var busy by mutableStateOf(false)
    private val permission=registerForActivityResult(ActivityResultContracts.RequestPermission()) { allowed ->
        if (!allowed) { pending=0; issue="未获相机权限，陪伴模式未开启。可在系统设置中允许。" }
        else if (lifecycle.currentState.isAtLeast(androidx.lifecycle.Lifecycle.State.RESUMED)) startPending()
    }
    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        setContent {
            MaterialTheme(colorScheme=palette) {
                var interval by remember { mutableStateOf(livePrefs().getInt(CAMERA_INTERVAL,60).toString()) }
                val seconds=interval.toIntOrNull() ?: 0
                AlertDialog(onDismissRequest={ if (!busy) finish() },title={ Text("陪伴模式 · 表情互动") },text={
                    Column(Modifier.verticalScroll(rememberScrollState()),verticalArrangement=Arrangement.spacedBy(12.dp)) {
                        Text("开启后，即使切换到其他应用，也会按间隔短暂打开前置相机。看到笑容时一起笑，惊讶时歪头，连续看到不开心的表情时轻声陪伴。")
                        Text("画面仅在手机内存中分析，用完立即清除，不保存照片、不上传。表情只是线索，可能看错。多人或看不清时不回应。",color=chatMuted)
                        OutlinedTextField(interval,{ if (it.length<=4 && it.all(Char::isDigit)) interval=it },singleLine=true,
                            label={Text("识别间隔（秒）")},supportingText={Text("15～3600 秒，间隔越长越省电")},
                            keyboardOptions=KeyboardOptions(keyboardType=KeyboardType.Number),isError=seconds !in 15..3600)
                        Text("可从通知或悬浮球停止。熄屏、隐藏悬浮球后自动结束，下次需手动开启。")
                        if (issue.isNotEmpty()) Text(issue,color=MaterialTheme.colorScheme.error)
                    }
                },confirmButton={ Button(enabled=!busy && seconds in 15..3600,onClick={
                    issue=""; pending=seconds
                    if (cameraAllowed()) startPending() else permission.launch(Manifest.permission.CAMERA)
                }) { Text(if (busy) "正在开启…" else "同意并开启") } },dismissButton={TextButton(enabled=!busy,onClick={finish()}) { Text("取消") }})
            }
        }
    }
    override fun onResume() { super.onResume(); if (cameraAllowed()) startPending() }
    private fun startPending() {
        if (busy || pending !in 15..3600 || isFinishing) return
        val interval=pending; pending=0
        if (!hasBall() || !canNotify() || !awake()) { issue="请先解锁，开启常驻悬浮球和通知。"; return }
        if (CompanionService.running || CompanionService.starting!=null) { finish(); return }
        busy=true
        lifecycleScope.launch {
            val ready=CompletableDeferred<Boolean>()
            CompanionService.starting=ready
            try {
                startForegroundService(Intent(this@CompanionActivity,CompanionService::class.java).putExtra("seconds",interval))
                if (withTimeoutOrNull(5000) { ready.await() }==true) finish()
                else issue="无法开启，请确认前置相机、通知和相机权限可用。"
            } catch (e: CancellationException) { throw e }
            catch (_: Exception) { issue="系统未允许开启相机陪伴。" }
            finally { if (CompanionService.starting===ready) CompanionService.starting=null; busy=false }
        }
    }
}

class CompanionService : Service() {
    companion object {
        private var active: CompanionService?=null
        internal var starting: CompletableDeferred<Boolean>?=null
        internal val running get()=active!=null
        internal fun stop() { active?.end() }
    }
    private val scope=CoroutineScope(SupervisorJob()+Dispatchers.Main.immediate)
    private val notifications get()=requireNotNull(getSystemService(NotificationManager::class.java))
    private val screenOff=object: BroadcastReceiver() {
        override fun onReceive(context: Context,intent: Intent) = end()
    }
    override fun onBind(intent: Intent?): IBinder? = null
    override fun onCreate() { super.onCreate(); registerReceiver(screenOff, IntentFilter(Intent.ACTION_SCREEN_OFF)) }
    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action=="stop") { end(); return START_NOT_STICKY }
        if (running) return START_NOT_STICKY
        val seconds=intent?.getIntExtra("seconds",0) ?: 0
        try {
            check(starting?.isActive==true && seconds in 15..3600 && awake() && cameraAllowed() && hasBall() && canNotify())
            val cameras=requireNotNull(getSystemService(CameraManager::class.java))
            check(cameras.cameraIdList.any { cameras.getCameraCharacteristics(it)[CameraCharacteristics.LENS_FACING]==CameraCharacteristics.LENS_FACING_FRONT })
            notifications.createNotificationChannel(NotificationChannel(CHANNEL,"相机陪伴",NotificationManager.IMPORTANCE_LOW))
            check(notifications.getNotificationChannel(CHANNEL)?.importance!=NotificationManager.IMPORTANCE_NONE)
            val stop=PendingIntent.getService(this,NOTICE,Intent(this,CompanionService::class.java).setAction("stop"),PendingIntent.FLAG_IMMUTABLE)
            startForeground(NOTICE,Notification.Builder(this,CHANNEL).setSmallIcon(R.drawable.orca)
                .setContentTitle("大肥鱼正在陪伴 · 前置相机")
                .setContentText("每 $seconds 秒本机分析一次，点此停止").setOngoing(true).setContentIntent(stop).setDeleteIntent(stop)
                .addAction(Notification.Action.Builder(null,"停止陪伴",stop).build()).build())
            active=this
            livePrefs().edit().putInt(CAMERA_INTERVAL,seconds).apply()
            starting?.complete(true)
            scope.launch {
                try {
                    withContext(Dispatchers.Default) {
                        LocalExpression(applicationContext).use { model ->
                            withContext(Dispatchers.Main.immediate) { monitor(model,seconds) }
                        }
                    }
                } catch (e: CancellationException) { throw e }
                catch (_: LinkageError) { failed() }
                catch (_: Exception) { failed() }
                finally { end() }
            }
        } catch (_: Exception) { starting?.complete(false); end() }
        return START_NOT_STICKY
    }
    private suspend fun monitor(model: LocalExpression, seconds: Int) = coroutineScope {
        val gate=MoodGate()
        var errors=0
        while (isActive && valid()) {
            val next=SystemClock.elapsedRealtime()+seconds*1000L
            if (canSample()) {
                try {
                    val result=sample(model)
                    errors=0
                    if (valid() && canSample()) gate.observe(result,SystemClock.elapsedRealtime())?.let { FishReactions.react(it) }
                } catch (e: CancellationException) { throw e }
                catch (_: Exception) {
                    gate.observe(null,SystemClock.elapsedRealtime())
                    if (++errors>=2) error("camera")
                    Toast.makeText(this@CompanionService,"前置相机暂不可用，已跳过本次识别。",Toast.LENGTH_SHORT).show()
                }
            } else gate.observe(null,SystemClock.elapsedRealtime())
            do { delay((next-SystemClock.elapsedRealtime()).coerceIn(1,1000)) }
            while (valid() && SystemClock.elapsedRealtime()<next)
        }
    }
    private fun canSample() = (application as OrcaApplication).home.service?.voiceBall()!=null &&
        PhoneAssistantService.connected?.controlling!=true && !BallVoiceService.running
    private fun valid() = active===this && awake() && cameraAllowed() && canNotify() && Settings.canDrawOverlays(this) &&
        notifications.getNotificationChannel(CHANNEL)?.importance!=NotificationManager.IMPORTANCE_NONE
    private fun failed() { Toast.makeText(this,"无法使用前置相机或本地表情模型，陪伴已停止。",Toast.LENGTH_LONG).show() }
    private fun end() {
        if (active===this) {
            active=null
            FishReactions.clearReaction()
        }
        scope.cancel()
        stopForeground(STOP_FOREGROUND_REMOVE); stopSelf()
    }
    override fun onDestroy() {
        if (active===this) active=null
        scope.cancel(); unregisterReceiver(screenOff); super.onDestroy()
    }

    @Suppress("DEPRECATION")
    @android.annotation.SuppressLint("MissingPermission")
    private suspend fun sample(model: LocalExpression): Expression? {
        val manager=requireNotNull(getSystemService(CameraManager::class.java))
        val id=manager.cameraIdList.first { manager.getCameraCharacteristics(it)[CameraCharacteristics.LENS_FACING]==CameraCharacteristics.LENS_FACING_FRONT }
        val info=manager.getCameraCharacteristics(id)
        val size=requireNotNull(info[CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP]).getOutputSizes(ImageFormat.JPEG)
            .filter { it.width.toLong()*it.height<=2100000 }.minBy { abs(it.width*it.height-640*480) }
        val display=requireNotNull(getSystemService(WindowManager::class.java)).defaultDisplay.rotation
        val rotation=((info[CameraCharacteristics.SENSOR_ORIENTATION] ?: 0)+display*90)%360
        val handler=Handler(Looper.getMainLooper())
        val reader=ImageReader.newInstance(size.width,size.height,ImageFormat.JPEG,2)
        val done=CompletableDeferred<Boolean>()
        var device: CameraDevice?=null
        var session: CameraCaptureSession?=null
        var jpeg: ByteArray?=null
        try {
            try {
                reader.setOnImageAvailableListener({ source ->
                    if (!done.isCompleted) try {
                        source.acquireLatestImage()?.use { image ->
                            val buffer=image.planes[0].buffer
                            check(buffer.remaining() in 1..8*1024*1024)
                            jpeg=ByteArray(buffer.remaining()).also { buffer.get(it) }
                        }
                        if (jpeg!=null) done.complete(true)
                    } catch (_: Exception) { done.complete(false) }
                },handler)
                val configured=object: CameraCaptureSession.StateCallback() {
                    override fun onConfigureFailed(s: CameraCaptureSession) { s.close(); done.complete(false) }
                    override fun onConfigured(s: CameraCaptureSession) {
                        if (done.isCompleted || !valid() || !canSample()) { s.close(); done.complete(false); return }
                        session=s
                        try {
                            val request=s.device.createCaptureRequest(CameraDevice.TEMPLATE_STILL_CAPTURE).apply {
                                addTarget(reader.surface); set(CaptureRequest.JPEG_ORIENTATION,0)
                            }
                            s.capture(request.build(),null,handler)
                        } catch (_: Exception) { done.complete(false) }
                    }
                }
                check(valid())
                manager.openCamera(id,object: CameraDevice.StateCallback() {
                    override fun onOpened(camera: CameraDevice) {
                        if (done.isCompleted || !valid() || !canSample()) { camera.close(); done.complete(false); return }
                        device=camera
                        try { camera.createCaptureSession(listOf(reader.surface),configured,handler) }
                        catch (_: Exception) { done.complete(false) }
                    }
                    override fun onDisconnected(camera: CameraDevice) { camera.close(); done.complete(false) }
                    override fun onError(camera: CameraDevice, error: Int) { camera.close(); done.complete(false) }
                },handler)
                check(withTimeoutOrNull(6000) { done.await() }==true)
            } finally {
                done.cancel()
                runCatching { reader.setOnImageAvailableListener(null,null) }
                runCatching { session?.close() }
                try { device?.close() } finally { reader.close() }
            }
            currentCoroutineContext().ensureActive()
            return withContext(Dispatchers.Default) { model.infer(checkNotNull(jpeg),rotation) }
        } finally { jpeg?.fill(0) }
    }
}
