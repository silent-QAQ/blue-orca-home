package com.blueorca.home

import android.app.WallpaperManager
import android.content.ComponentName
import android.content.Intent
import android.hardware.Sensor
import android.hardware.SensorManager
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
import kotlinx.coroutines.*

@Composable
internal fun VisualPicker(kind: Visual, label: String, changed: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var loading by remember { mutableStateOf(false) }
    var issue by remember { mutableStateOf("") }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) scope.launch {
            loading = true
            issue = ""
            try {
                withContext(Dispatchers.IO) { context.importVisual(uri, kind) }
                changed()
            } catch (e: CancellationException) { throw e }
            catch (e: IllegalArgumentException) { issue = e.message?.takeIf { it.length < 70 && '/' !in it } ?: "文件格式不受支持" }
            catch (_: Exception) { issue = "无法导入，请检查文件格式和可用存储空间。" }
            finally { loading = false }
        }
    }
    OutlinedButton(onClick = {
        try { picker.launch(if (kind == Visual.Video) arrayOf("video/*") else arrayOf("image/*")) }
        catch (_: Exception) { issue = "请先安装系统文件选择器" }
    }, enabled = !loading) { Text(if (loading) "导入中…" else label) }
    if (issue.isNotEmpty()) Text(issue, color = MaterialTheme.colorScheme.error)
}

@Composable
internal fun Live2dSettings() {
    val context = LocalContext.current
    val prefs = remember(context) { context.livePrefs() }
    var enabled by remember { mutableStateOf(prefs.getBoolean("enabled", true)) }
    var gyro by remember { mutableStateOf(prefs.getBoolean("gyro", false)) }
    val hasGyro = remember { context.getSystemService(SensorManager::class.java)?.getDefaultSensor(Sensor.TYPE_GYROSCOPE) != null }
    var status by remember { mutableStateOf("") }
    var path by remember { mutableStateOf(prefs.getString("background_path", null)) }
    var failed by remember { mutableStateOf(false) }
    DisposableEffect(prefs) {
        val listener = android.content.SharedPreferences.OnSharedPreferenceChangeListener { p, _ ->
            path = p.getString("background_path", null)
            failed = p.getLong("background_failed", -1L) == p.getLong("background_revision", 0L)
        }
        prefs.registerOnSharedPreferenceChangeListener(listener)
        onDispose { prefs.unregisterOnSharedPreferenceChangeListener(listener) }
    }
    ChatCard {
        Text("桌面与锁屏壁纸", fontWeight = FontWeight.Bold)
        Text("聊天和动态壁纸共用背景。请在系统预览中选择桌面或桌面与锁屏，具体选项由手机系统提供。", color = chatMuted)
        Button(onClick = {
            try {
                context.startActivity(Intent(WallpaperManager.ACTION_CHANGE_LIVE_WALLPAPER)
                    .putExtra(WallpaperManager.EXTRA_LIVE_WALLPAPER_COMPONENT, ComponentName(context, LiveWallpaperService::class.java)))
            } catch (_: Exception) {
                runCatching { context.startActivity(Intent(WallpaperManager.ACTION_LIVE_WALLPAPER_CHOOSER)) }
                    .onFailure { status = "请在系统动态壁纸列表中选择“大肥鱼 Live2D”。" }
            }
        }, modifier = Modifier.fillMaxWidth()) { Text("打开系统壁纸预览与设置") }
        if (status.isNotEmpty()) Text(status)
        HorizontalDivider()
        Text(when (path) {
            null -> "默认背景"
            context.visualFile(Visual.Video).path -> "视频背景 · 静音循环"
            else -> "图片背景"
        }, fontWeight = FontWeight.Bold)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            VisualPicker(Visual.Image, "选择图片") {}
            VisualPicker(Visual.Video, "选择视频") {}
        }
        Text("图片最多 16 MiB，视频最多 256 MiB，建议使用竖屏 H.264 MP4。", color = chatMuted)
        if (failed) Text("当前背景无法播放，请更换文件。", color = MaterialTheme.colorScheme.error)
        if (path != null) TextButton(onClick = {
            prefs.edit().remove("background_path").putLong("background_revision", System.nanoTime()).apply()
            context.visualFile(Visual.Image).delete()
            context.visualFile(Visual.Video).delete()
        }) { Text("恢复默认背景") }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("在聊天页显示 Live2D", Modifier.weight(1f))
            Switch(enabled, { enabled = it; prefs.edit().putBoolean("enabled", it).apply() })
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(if (hasGyro) "陀螺仪跟随 · 转动手机试试" else "设备没有陀螺仪", Modifier.weight(1f))
            Switch(gyro && hasGyro, { gyro = it; prefs.edit().putBoolean("gyro", it).apply() }, enabled = hasGyro)
        }
    }
    var actions by remember { mutableStateOf(prefs.actions()) }
    var editor by remember { mutableStateOf<FishAction?>(null) }
    fun save(next: List<FishAction>) {
        prefs.edit().putString("actions", encodeActions(next)).apply()
        actions = next
        editor = null
    }
    ChatCard {
        Text("动作与表情 · ${actions.size}/$MAX_ACTIONS", fontWeight = FontWeight.Bold)
        Text("点播放查看效果。已启用的动作也可由聊天模型触发。", color = chatMuted)
        Row {
            Button(onClick = { editor = FishAction("", "nod", "smile") }, enabled = actions.size < MAX_ACTIONS) { Text("注册动作") }
            TextButton(onClick = { save(actions + fishDefaults.filter { a -> actions.none { it.id == a.id } }.take(MAX_ACTIONS - actions.size)) }) { Text("补回内置动作") }
        }
        for (a in actions) {
            HorizontalDivider()
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text(a.label(), fontWeight = FontWeight.Bold)
                    Text(if (a.enabled) "${a.duration} ms · ${a.strength}%" else "已停用", color = chatMuted, style = MaterialTheme.typography.bodySmall)
                }
                TextButton(onClick = { prefs.trigger(a.id) }, enabled = a.enabled) { Text("播放") }
                TextButton(onClick = { editor = a }) { Text("编辑") }
            }
        }
    }
    editor?.let { original ->
        var draft by remember(original) { mutableStateOf(original) }
        val duplicate = actions.any { it.id != original.id && it.id == draft.id }
        AlertDialog(onDismissRequest = { editor = null }, title = { Text(if (original.id.isEmpty()) "注册动作" else "编辑动作") },
            text = { Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(draft.id, { draft = draft.copy(id = it) }, singleLine = true, label = { Text("动作名") },
                    isError = duplicate, supportingText = { Text(if (duplicate) "已有同名动作" else "1～24 个汉字、字母、数字或下划线") })
                ChatChoice("动作", draft.gesture, gestures.toList(), true) { draft = draft.copy(gesture = it) }
                ChatChoice("表情", draft.face, faces.toList(), true) { draft = draft.copy(face = it) }
                Text("时长 ${draft.duration} ms")
                Slider(draft.duration.toFloat(), { draft = draft.copy(duration = it.toInt()) }, valueRange = 300f..6000f)
                Text("强度 ${draft.strength}%")
                Slider(draft.strength.toFloat(), { draft = draft.copy(strength = it.toInt()) }, valueRange = 10f..100f)
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("启用", Modifier.weight(1f)); Switch(draft.enabled, { draft = draft.copy(enabled = it) })
                }
                if (original.id.isNotEmpty()) TextButton(onClick = { save(actions - original) }) { Text("删除此动作", color = MaterialTheme.colorScheme.error) }
            } }, dismissButton = { TextButton(onClick = { editor = null }) { Text("取消") } },
            confirmButton = { Button(enabled = draft.valid() && !duplicate, onClick = {
                save(if (original.id.isEmpty()) actions + draft else actions.map { if (it == original) draft else it })
                if (draft.enabled) prefs.trigger(draft.id)
            }) { Text(if (draft.enabled) "保存并播放" else "保存") } })
    }
}
