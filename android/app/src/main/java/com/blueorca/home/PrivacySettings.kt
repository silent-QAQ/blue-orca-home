package com.blueorca.home

import android.Manifest
import android.content.ContentResolver
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.PowerManager
import android.provider.Settings
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject

@Composable
internal fun PrivacySettings(home: HomeRuntime, back: () -> Unit) {
    val context = LocalContext.current
    val activity = LocalActivity.current
    val scope = rememberCoroutineScope()
    var pending by rememberSaveable { mutableStateOf<BackgroundTask?>(null) }
    var issue by remember { mutableStateOf("") }
    var confirmExit by remember { mutableStateOf(false) }
    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        pending?.let { if (granted) home.setEnabled(it, true) }
        pending = null
        if (!granted || !context.canNotify()) issue = "请先允许应用发送后台任务通知。"
    }
    var exporting by remember { mutableStateOf(false) }
    var accessRefresh by remember { mutableIntStateOf(0) }
    val settingsLauncher = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) {
        accessRefresh++
    }
    val overlayAllowed = remember(accessRefresh) { Settings.canDrawOverlays(context) }
    val batteryExempt = remember(accessRefresh) {
        context.getSystemService(PowerManager::class.java)?.isIgnoringBatteryOptimizations(context.packageName) == true
    }
    var result by rememberSaveable { mutableStateOf("") }
    val create = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/json")) { uri ->
        if (uri != null && !exporting) {
            exporting = true
            val resolver = context.applicationContext.contentResolver
            scope.launch {
                try {
                    withContext(Dispatchers.IO) {
                        require(uri.scheme == ContentResolver.SCHEME_CONTENT)
                        val report = orcaCall(home.path, JSONObject().put("op", "diagnostics"))
                        requireNotNull(resolver.openOutputStream(uri, "wt")).use { it.write(report.toByteArray(Charsets.UTF_8)) }
                    }
                    result = "诊断文件已保存。"
                } catch (e: CancellationException) { throw e }
                catch (_: Exception) { result = "导出失败，请检查存储空间与文件位置。" }
                finally { exporting = false }
            }
        }
    }
    BackHandler { if (!exporting) back() }
    Column(Modifier.fillMaxSize().safeDrawingPadding().padding(horizontal = 16.dp),
        horizontalAlignment = Alignment.CenterHorizontally) {
        Row(Modifier.widthIn(max = 580.dp).fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            SidebarButton()
            TextButton(onClick = back, enabled = !exporting) { Text("返回设置") }
            Text(AppPage.Privacy.title, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
        }
        Column(Modifier.widthIn(max = 580.dp).fillMaxWidth().verticalScroll(rememberScrollState()).padding(vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)) {
            ChatCard {
                Text("相机陪伴", fontWeight = FontWeight.Bold)
                Text("仅从悬浮球手动开启。画面只在内存中处理，表情结果仅用于本地互动。无需联网，不生成照片或识别记录。熄屏后自动停止。", color = chatMuted)
                HorizontalDivider()
                Text("后台运行", fontWeight = FontWeight.Bold)
                Text("通知是用户可见的后台服务入口。常驻选项会让服务在没有聊天和渠道任务时继续显示通知，以提高进程存活机会；Android 或厂商仍可停止它。", color = chatMuted)
                BackgroundTask.entries.filter { it != BackgroundTask.Ball }.forEach { task ->
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(task.label, Modifier.weight(1f))
                        Switch(home.enabled(task), { enabled ->
                            issue = ""
                            when {
                                !enabled -> home.setEnabled(task, false)
                                Build.VERSION.SDK_INT >= 33 && context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED -> {
                                    pending = task
                                    permission.launch(Manifest.permission.POST_NOTIFICATIONS)
                                }
                                context.canNotify() -> home.setEnabled(task, true)
                                else -> issue = "请在系统设置中打开后台任务通知。"
                            }
                        }, enabled = pending == null)
                    }
                }
                if (!home.notificationAllowed) Text("系统通知未开启，后台运行不可用。", color = chatMuted)
                if (issue.isNotEmpty()) Text(issue, color = MaterialTheme.colorScheme.error)
                TextButton(onClick = {
                    try {
                        context.startActivity(Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName))
                    } catch (_: RuntimeException) { issue = "请手动打开系统设置中的应用通知。" }
                }) { Text("系统通知设置") }
                Text("工具审批请返回应用处理。系统可能限制后台时长。进程退出后仅恢复已保存的消息，草稿不会写入磁盘。", color = chatMuted)
            }
            ChatCard {
                Text("系统后台权限引导", fontWeight = FontWeight.Bold)
                Text("这些特殊访问权限由系统管理，按需开启即可。悬浮球可在设置首页开启。", color = chatMuted)
                Text("电池优化：${if (batteryExempt) "已允许后台不受常规电池优化限制" else "仍受系统电池优化管理"}")
                OutlinedButton(onClick = {
                    try {
                        settingsLauncher.launch(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS))
                    } catch (_: RuntimeException) { issue = "请在系统设置中搜索“电池优化”并允许大肥鱼之家后台运行。" }
                }, modifier = Modifier.fillMaxWidth()) { Text("打开电池优化设置") }
                Text("浮于其他应用上层：${if (overlayAllowed) "已授权" else "未授权"}")
                OutlinedButton(onClick = {
                    try {
                        settingsLauncher.launch(Intent(Settings.ACTION_MANAGE_OVERLAY_PERMISSION).setData(android.net.Uri.parse("package:${context.packageName}")))
                    } catch (_: RuntimeException) { issue = "请在系统设置的特殊应用权限中开启“显示在其他应用上层”。" }
                }, modifier = Modifier.fillMaxWidth()) { Text("打开悬浮窗权限设置") }
                OutlinedButton(onClick = {
                    try {
                        settingsLauncher.launch(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS).setData(android.net.Uri.parse("package:${context.packageName}")))
                    } catch (_: RuntimeException) { issue = "请在系统设置中打开大肥鱼之家应用详情。" }
                }, modifier = Modifier.fillMaxWidth()) { Text("打开应用详情（自启动与电池管理）") }
                Text("不同品牌的“自启动”“后台弹出界面”入口不同，可在应用详情或手机管家中搜索“大肥鱼之家”。小窗/Picture-in-Picture 由应用功能与系统支持决定，不是通用运行时权限。返回本页时会刷新授权状态。", color = chatMuted)
            }
            ChatCard {
                Text("隐私与诊断", fontWeight = FontWeight.Bold)
                Text("文件包含版本、数据条数及近期操作的时间、类别和结果，不含密钥和聊天正文。请在分享前检查内容。", color = chatMuted)
                OutlinedButton(onClick = {
                    result = ""
                    try { create.launch("blue-orca-diagnostics.json") }
                    catch (_: RuntimeException) { result = "未能打开系统文件选择器。" }
                }, modifier = Modifier.fillMaxWidth(), enabled = !exporting) { Text("导出本机诊断 JSON") }
                if (exporting) LinearProgressIndicator(Modifier.fillMaxWidth())
                if (result.isNotEmpty()) Text(result)
            }
            OutlinedButton(onClick = { confirmExit = true }, modifier = Modifier.fillMaxWidth(), enabled = !exporting && activity != null) {
                Text("停止任务并退出应用")
            }
        }
    }
    if (confirmExit) ChatConfirm("确定退出？", "将停止本轮对话和消息渠道，并清除当前草稿。已发出的外部操作可能仍然生效。",
        "停止并退出", { confirmExit = false }) {
        confirmExit = false
        home.exit()
        activity?.finishAndRemoveTask()
    }
}
