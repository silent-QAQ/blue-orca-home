package com.blueorca.home

import android.app.WallpaperManager
import android.content.ComponentName
import android.content.Intent
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.*
import androidx.compose.material3.Button
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File

@Composable
internal fun Live2dSettings() {
    val context = LocalContext.current
    val prefs = remember(context) { context.getSharedPreferences("live2d", android.content.Context.MODE_PRIVATE) }
    val scope = rememberCoroutineScope()
    var enabled by remember { mutableStateOf(prefs.getBoolean("enabled", true)) }
    var status by remember { mutableStateOf("") }
    val chooseBackground = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri: Uri? ->
        if (uri != null) scope.launch {
            try {
                val target = File(context.filesDir, "live2d/background-image")
                withContext(Dispatchers.IO) {
                    context.contentResolver.openInputStream(uri).use { input ->
                requireNotNull(input) { "无法读取所选图片" }.use { source ->
                            target.outputStream().use { output ->
                                val buffer = ByteArray(32 * 1024)
                                var total = 0L
                                while (true) {
                                    val n = source.read(buffer)
                                    if (n < 0) break
                                    total += n
                                    require(total <= 16L * 1024 * 1024) { "背景图片不能超过 16 MiB" }
                                    output.write(buffer, 0, n)
                                }
                            }
                        }
                    }
                }
                prefs.edit().putString("background_path", target.absolutePath).apply()
                status = "背景图片已保存。"
            } catch (e: Exception) {
                status = e.message ?: "背景图片导入失败。"
            }
        }
    }
    ChatCard {
        Text("桌面与锁屏壁纸", style = androidx.compose.material3.MaterialTheme.typography.titleMedium,
            fontWeight = androidx.compose.ui.text.font.FontWeight.Bold)
        Text("点击下方按钮打开 Android 系统预览，再在系统页面选择设为桌面，或同时设为桌面和锁屏。",
            color = chatMuted)
        HorizontalDivider(Modifier.padding(vertical = 2.dp))
        Text("Live2D 形象与背景")
        Text("当前内置形象为大肥鱼；可替换背景图片。暂不支持导入其他 Cubism 模型包。", color = chatMuted)
        Row(verticalAlignment = androidx.compose.ui.Alignment.CenterVertically) {
            Text("在聊天页显示 Live2D 并提供动作", Modifier.weight(1f))
            Switch(enabled, {
                enabled = it
                prefs.edit().putBoolean("enabled", it).apply()
            })
        }
        Text("此开关控制应用内聊天形象，不影响系统壁纸设置。", color = chatMuted,
            style = androidx.compose.material3.MaterialTheme.typography.bodySmall)
        Text("动作来自本机解析的动作参数清单。模型最多输出一个受限动作标记，由本地渲染器执行；服务端渠道不接收动作指令。", color = chatMuted)
        TextButton(onClick = { chooseBackground.launch(arrayOf("image/png", "image/jpeg", "image/webp")) },
            modifier = Modifier.fillMaxWidth()) { Text("选择背景图片（最多 16 MiB）") }
        Button(onClick = {
            try {
                context.startActivity(Intent(WallpaperManager.ACTION_CHANGE_LIVE_WALLPAPER)
                    .putExtra(WallpaperManager.EXTRA_LIVE_WALLPAPER_COMPONENT,
                        ComponentName(context, LiveWallpaperService::class.java)))
                status = "已打开系统壁纸预览，请在系统界面确认设置范围。"
            } catch (_: Exception) {
                status = "无法打开系统壁纸预览，请从系统壁纸列表选择“大肥鱼 Live2D”。"
            }
        }, modifier = Modifier.fillMaxWidth()) { Text("打开系统壁纸预览与设置") }
        if (status.isNotBlank()) Text(status)
    }
}
