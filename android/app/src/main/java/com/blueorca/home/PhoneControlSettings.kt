package com.blueorca.home

import android.Manifest
import android.content.Intent
import android.os.Build
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import org.json.JSONObject

@Composable
internal fun PhoneControlSettings() {
    val context = LocalContext.current
    val prefs = context.livePrefs()
    var shortcut by remember { mutableStateOf(prefs.getBoolean("volume_voice", false)) }
    val service = PhoneAssistantService.connected
    var automatic by remember(service) { mutableStateOf(false) }
    var task by remember { mutableStateOf("") }
    var target by remember(service) { mutableStateOf<JSONObject?>(null) }
    var targetAttempt by remember { mutableIntStateOf(0) }
    var targetLoading by remember { mutableStateOf(true) }
    var error by remember { mutableStateOf("") }
    val notifications = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        error = if (it) "已授权，请再次点开启接管。" else "接管期间需要显示通知。"
    }
    ChatCard {
        Text("手机助手", fontWeight = FontWeight.Bold)
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("同时按音量＋和音量－开启自由语音", Modifier.weight(1f))
            Switch(shortcut, {
                shortcut = it
                prefs.edit().putBoolean("volume_voice", it).apply()
                service?.updateKeys()
            })
        }
        Text("解锁时短按，再按一次结束。部分系统会优先使用音量快捷键，可以改从悬浮球开启。", color = chatMuted)
        if (service == null) {
            Text("组合键和手机接管需要在系统无障碍设置中启用「大肥鱼之家 · 手机助手」。开启服务后仍需手动开始接管。")
            OutlinedButton(onClick = {
                runCatching { context.startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)) }
                    .onFailure { error = "请在系统设置中搜索「无障碍」。" }
            }) { Text("打开无障碍设置") }
        } else Text("无障碍服务已连接", color = chatMuted)
        HorizontalDivider()
        Text("打开应用",fontWeight=FontWeight.Bold)
        Text("按名称查找桌面应用，重名时手动选择。无需截图或视觉模型。",color=chatMuted)
        OutlinedButton(onClick={ context.showAppPicker() }) { Text("查找并打开应用") }
        var commands by remember { mutableStateOf(prefs.getBoolean("open_commands",false)) }
        Row(verticalAlignment=Alignment.CenterVertically) {
            Text("用聊天或悬浮球语音说「打开微信」",Modifier.weight(1f))
            Switch(commands, { commands=it; prefs.edit().putBoolean("open_commands",it).apply() },enabled=service!=null)
        }
        Text("开启后，明确的打开指令在手机上处理，不发给聊天模型。语音转写仍按你的输入设置进行。",color=chatMuted)
        HorizontalDivider()
        Text("手机接管 · 视觉 Agent", fontWeight = FontWeight.Bold)
        if (Build.VERSION.SDK_INT < 30) Text("无障碍截图需要 Android 11 或更高版本。")
        else if (service?.controlling == true) {
            Text(if (service.automatic) "自动接管中 · 可从通知栏随时停止" else "接管中 · 可从通知栏随时停止")
            Button(onClick = { service.stopControl() }) { Text("停止接管") }
        } else if (service != null) {
            LaunchedEffect(service, targetAttempt) {
                target = null
                targetLoading = true
                error = ""
                try {
                    target = mediaRequest((context.applicationContext as OrcaApplication).home.path,
                        chatRequest("capture_target", "purpose" to "vision"))
                } catch (e: CancellationException) { throw e }
                catch (e: Exception) { error = chatError(e) + "，请在模型中心配置视觉识图。" }
                finally { targetLoading = false }
            }
            Text("截图和任务会发给下方模型，截图不存入媒体库。单次最多 5 分钟、12 次点击。", color = chatMuted)
            if (target == null) {
                if (targetLoading) Text("正在检查视觉识图配置…", color = chatMuted)
                else OutlinedButton(onClick = { targetAttempt++ }) { Text("重新检查识图配置") }
            }
            target?.let { dest ->
                Text("视觉识图：${dest.string("provider")} · ${dest.string("model")}")
                OutlinedTextField(task, { task = it.take(500) }, Modifier.fillMaxWidth(), maxLines = 4,
                    label = { Text("希望 Agent 做什么？") }, placeholder = { Text("例如：在相册中打开收藏夹") })
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("允许 Agent 跨应用自动操作", Modifier.weight(1f))
                    Switch(automatic, { automatic = it })
                }
                Text(if (automatic) "启动后，Agent 会自主打开桌面应用、识屏和点击。通知栏显示进度，点通知即可停止。遇到异常或画面无变化时结束任务。" else "仅限一个应用。切到目标应用后点「识别此屏」，核对十字标记后确认或跳过。", color = chatMuted)
                Button(enabled = task.isNotBlank(), onClick = {
                    error = ""
                    if (Build.VERSION.SDK_INT >= 33 && context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) !=
                        android.content.pm.PackageManager.PERMISSION_GRANTED) notifications.launch(Manifest.permission.POST_NOTIFICATIONS)
                    else service.startControl(task.trim(), dest, automatic)
                }) { Text(if (automatic) "开始跨应用接管" else "开启手机接管") }
            }
            if (service.result.isNotBlank()) Text(service.result)
        }
        if (error.isNotEmpty()) Text(error, color = MaterialTheme.colorScheme.error)
    }
}

@Composable
internal fun PhoneControlButton() {
    var show by remember { mutableStateOf(false) }
    TextButton(onClick = { show = true }) { Text(if (PhoneAssistantService.connected?.controlling == true) "接管中" else "接管") }
    if (show) AlertDialog(onDismissRequest = { show = false }, confirmButton = {
        TextButton(onClick = { show = false }) { Text("关闭") }
    }, text = { Column(Modifier.verticalScroll(rememberScrollState()).padding(vertical = 4.dp)) { PhoneControlSettings() } })
}
