package com.blueorca.home

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.net.Uri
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

private const val issueUrl = "https://github.com/silent-QAQ/blue-orca-home/issues/new"
private val chapters = listOf(
    "第一天 · 选一座塔安家" to
        "挑选一座传送塔作为起点，画一个 32×32 的像素形象。按目前的方案，你会带着 200 鲸币和 8 格田契出发。先在河边开田，还是进森林找木料，由你决定。",
    "探索 · 记下回家的路" to
        "你只能看到身边的一片地图。沿河探路，记住矿点和渡口，再看天气安排采集、垂钓或灌溉。五座塔连接不同区域，出发前要考虑返程和行李。",
    "制造 · 把收成交给谁" to
        "职业可以兼修。比如留一半作物做种子，把另一半交给炼金师加工，带上成品去塔区当面交易。你更愿意自己跑商，还是请邻居帮忙？",
    "共建 · 从营地到城市" to
        "先搭一间自己的小屋，设计地面和家具，再和伙伴组建三人营地。大家可以分工种田、造路和备料，一起决定下一座公共建筑建在哪里。",
    "陪伴 · 给 Agent 一份委托" to
        "你和 Agent 共用一个居民、背包和视野。比如让它照料农田、记下缺少的材料，交易则留给你确认。你希望哪些事能自动完成，哪些事必须先问你？",
)

@Composable
internal fun TownPreview() {
    val context = LocalContext.current
    var draft by rememberSaveable { mutableStateOf("") }
    var message by rememberSaveable { mutableStateOf("") }
    Column(Modifier.fillMaxSize().imePadding().padding(horizontal = 14.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Row(Modifier.widthIn(max = 640.dp).fillMaxWidth().heightIn(min = 56.dp), verticalAlignment = Alignment.CenterVertically) {
            SidebarButton()
            Text("AI 小镇", Modifier.weight(1f), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
            Surface(shape = MaterialTheme.shapes.medium, color = MaterialTheme.colorScheme.primaryContainer) {
                Text("建设中", Modifier.padding(horizontal = 12.dp, vertical = 6.dp))
            }
        }
        Column(Modifier.widthIn(max = 640.dp).fillMaxWidth().weight(1f).verticalScroll(rememberScrollState()).padding(vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Text("玩法预览", style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold)
            Text("暂未开放游玩。以下是玩法草案，数值和规则可能调整。", color = chatMuted)
            chapters.forEach { (title, text) ->
                ChatCard {
                    Text(title, fontWeight = FontWeight.Bold, color = MaterialTheme.colorScheme.primary)
                    Text(text)
                }
            }
            ChatCard {
                Text("一起设计小镇", fontWeight = FontWeight.Bold)
                OutlinedTextField(draft, { draft = it.take(400); message = "" }, Modifier.fillMaxWidth(), minLines = 3,
                    label = { Text("玩法建议") }, placeholder = { Text("你最想先玩什么？希望怎样玩？") },
                    supportingText = { Text("${draft.length}/400") })
                Text("打开 GitHub 时会带上草稿。登录后由你确认公开提交，请勿填写个人信息。", color = chatMuted, style = MaterialTheme.typography.bodySmall)
                Button(enabled = draft.isNotBlank(), onClick = {
                    val uri = Uri.parse(issueUrl).buildUpon().appendQueryParameter("title", "[AI 小镇] 玩法建议")
                        .appendQueryParameter("body", draft.trim()).build()
                    message = runCatching {
                        context.startActivity(Intent(Intent.ACTION_VIEW, uri))
                        "请在 GitHub 页面完成提交。"
                    }.getOrElse { "无法打开浏览器，请复制建议后前往 $issueUrl 提交。" }
                }) { Text("前往 GitHub 提交建议") }
                TextButton(enabled = draft.isNotBlank(), onClick = {
                    context.getSystemService(ClipboardManager::class.java)?.setPrimaryClip(ClipData.newPlainText("小镇建议", draft))
                    message = "已复制，尚未提交。"
                }) { Text("复制建议") }
                if (message.isNotEmpty()) Text(message, color = chatMuted)
            }
        }
    }
}
