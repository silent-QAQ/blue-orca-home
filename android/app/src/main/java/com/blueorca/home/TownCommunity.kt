package com.blueorca.home

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import org.json.JSONObject

internal val townTopics = mapOf("daily" to "日报", "guild" to "合作社", "forum" to "论坛",
    "calendar" to "活动", "school" to "师徒与声誉", "council" to "议会")
private val settings = mapOf("notice" to "公示", "open" to "开放入镇", "market_fee_bp" to "市场手续费（基点）",
    "dry" to "旱田费用", "wet" to "水田费用", "starter" to "安家补贴", "daily_cap" to "每日收购上限", "graduation" to "毕业奖励")
private val labels = mapOf("pending" to "待审核", "active" to "教学中", "graduated" to "已毕业", "accepted" to "已接受",
    "declined" to "已拒绝", "owner" to "社长", "officer" to "理事", "member" to "社员", "open" to "投票中",
    "executed" to "已执行", "passed" to "已通过", "failed" to "未通过", "rejected" to "已驳回", "deposit" to "存入",
    "withdraw" to "取出", "expired" to "过期", "fund" to "捐款", "payout" to "拨款", "contribute" to "任务贡献",
    "publish" to "发布帖子", "comment" to "回复帖子", "graduate" to "毕业", "found" to "创建合作社", "propose" to "发起提案",
    "discuss" to "参与讨论", "collect" to "代收", "approve" to "验收设计")
private fun JSONObject.label(field: String) = labels[optString(field)] ?: optString(field)

@Composable
private fun TownText(label: String, busy: Boolean, limit: Int = 1200): String {
    var text by remember(label) { mutableStateOf("") }
    OutlinedTextField(text, { if (it.codePointCount(0, it.length) <= limit) text = it }, Modifier.fillMaxWidth(),
        enabled = !busy, maxLines = 4, label = { Text(label) })
    return text.trim()
}

@Composable
private fun Decision(busy: Boolean, choose: (Boolean) -> Unit) {
    TownRow {
        Button({ choose(true) }, enabled = !busy) { Text("同意") }
        OutlinedButton({ choose(false) }, enabled = !busy) { Text("拒绝") }
    }
}

@Composable
internal fun TownCommunity(s: TownSnapshot, topic: String, data: JSONObject, contacts: List<JSONObject>, busy: Boolean, act: TownAct) {
    val prices = s.map.crops.values.joinToString("　") { "${it.name} ${it.price * it.multiplier}" + if (it.multiplier == 2) "（双倍）" else "" }
    CommunityPanel(CommunityResident(s.map.self.id, s.map.now, s.coins, s.unread,
        s.map.economy.optString("graduation"), s.map.crops.mapValues { it.value.name }, prices,
        s.map.bag.associate { it.id to (it to 1) }, s.map.bag.size < 100), topic, data, contacts, busy, act)
}

private data class CommunityResident(val me: String, val now: Long, val coins: Long, val unread: Int,
    val graduation: String, val crops: Map<Int, String>, val prices: String,
    val batches: Map<String, Pair<TownBatch, Int>>, val free: Boolean, val frontier: Boolean = false, val venue: String? = null)

@Composable
internal fun FrontierCommunity(state: JSONObject, catalog: JSONObject, topic: String, data: JSONObject,
    members: List<TownMember>, busy: Boolean, act: TownAct) {
    val inventory = state.rows("inventory")
    val batches = inventory.mapNotNull {
        val item = it.optString("item")
        if (!item.startsWith("crop:")) return@mapNotNull null
        val crop = item.substringAfter(':').toIntOrNull() ?: return@mapNotNull null
        val expiry = runCatching { java.time.Instant.parse(it.getString("expires_at")).epochSecond }.getOrNull() ?: return@mapNotNull null
        val id = it.getString("id")
        id to (TownBatch(id, crop, expiry) to it.getInt("quantity"))
    }.toMap()
    val friends = members.filter { it.status == "friend" }.map { townData("id" to it.id, "name" to it.name) }
    val s = CommunityResident(state.getString("resident_id"), java.time.Instant.parse(state.getString("server_time")).epochSecond,
        state.getJSONObject("wallet").getLong("available_coins"), members.sumOf { it.unread },
        data.nullableString("graduation").orEmpty(), catalog.rows("crops").associate { it.getInt("id") to it.getString("name") },
        "前往传送塔交易柜台查看当日收购价。", batches, inventory.size < state.optInt("inventory_capacity"),
        frontier = true, venue = state.optJSONObject("location")?.nullableString("market_venue_id"))
    CommunityPanel(s, topic, data, friends, busy) { _, envelope ->
        val args = envelope.getJSONObject("task")
        val op = args.remove("op")
        act("community.$op", args)
    }
}

@Composable
private fun CommunityBatch(s: CommunityResident, busy: Boolean, crop: Int? = null, max: Int = Int.MAX_VALUE): TownBatch? {
    val choices = s.batches.filterValues { (batch, count) -> count <= max && batch.expires > s.now && (crop == null || batch.crop == crop) }
    if (choices.isEmpty()) { Text("暂无可用作物"); return null }
    val id = TownChoice("整批作物", choices.mapValues { (_, entry) ->
        val (batch, quantity) = entry
        "${s.crops[batch.crop]} × $quantity · ${townTime(batch.expires)} 到期 · ${batch.id.takeLast(4)}"
    }, busy)
    return choices[id]?.first
}

@Composable
private fun CommunityPanel(s: CommunityResident, topic: String, data: JSONObject, contacts: List<JSONObject>, busy: Boolean, act: TownAct) {
    val me = s.me
    val friends = contacts.associate { it.getString("id") to (it.getString("name") + " · " + it.getString("id").takeLast(5)) }
    fun task(op: String, vararg args: Pair<String, Any?>) = act("community", townData("task" to townData("op" to op, *args)))
    when (topic) {
        "daily" -> {
            Text("${data.optInt("unread")} 条新通知 · ${s.unread} 条未读私聊")
            Text("今日收购价", style = MaterialTheme.typography.titleMedium)
            Text(s.prices)
            for (issue in data.rows("issues")) {
                val summary = issue.optJSONObject("summary") ?: continue
                val hot = summary.rows("hot").joinToString("、") { "${it.label("kind")} × ${it.optInt("n")}" }
                Text("${issue.optString("day")} · 即将举行 ${summary.optInt("upcoming")} 场活动 · 热点 ${hot.ifBlank { "暂无" }}")
                val prices = summary.rows("prices")
                if (prices.isNotEmpty()) {
                    var show by remember(issue.optString("day")) { mutableStateOf(false) }
                    TextButton({ show = !show }) { Text(if (show) "收起往日行情" else "展开往日行情") }
                    if (show) for (price in prices) {
                        val item = price.optString("item")
                        val name = item.removePrefix("crop:").toIntOrNull()?.let { s.crops[it] } ?: item
                        Text("$name · ${price.optInt("price")} 鲸币 / ${price.optInt("group_size")} 份" +
                            if (price.optBoolean("doubled")) "（双倍）" else "")
                    }
                }
            }
            HorizontalDivider()
            for (e in data.rows("events")) Text("${e.optString("name")} · ${e.label("kind")}")
        }
        "guild" -> Guild(s, data, busy, act)
        "calendar" -> {
            if (friends.isEmpty()) Text("添加好友后可发起活动。")
            else {
                val other = TownChoice("邀请好友", friends, busy)
                val title = TownText("活动名称", busy, 100)
                val mins = TownNumber("多少分钟后开始（至少 2）", busy, "30")
                Button({ task("invite", "other" to other, "title" to title, "starts" to s.now + (mins ?: 0) * 60L) },
                    enabled = !busy && title.isNotBlank() && mins != null && mins in 2..525600) { Text("发出邀请") }
            }
            for (item in data.rows("items")) {
                HorizontalDivider()
                Text("${townTime(item.getLong("starts"))} · ${item.optString("title")} · ${item.optString("name")} · ${item.label("response")}")
                if (item.optString("guest") == me && item.optString("response") == "pending" && item.getLong("starts") > s.now)
                    Decision(busy) { task("respond", "id" to item.getLong("id"), "accept" to it) }
            }
        }
        "school" -> {
            val lessons = data.rows("lessons")
            if (friends.isNotEmpty() && lessons.none { it.optString("student") == me }) {
                val other = TownChoice("选择导师", friends, busy)
                Button({ task("request_mentor", "other" to other) }, enabled = !busy) { Text("申请拜师") }
            } else if (friends.isEmpty()) Text("添加好友后可向好友拜师。")
            for (item in lessons) key(item.getLong("id")) {
                val id = item.getLong("id")
                val student = item.optString("student") == me
                val state = item.getString("state")
                Text("${if (student) "导师" else "学徒"} ${item.optString("name")} · ${item.label("state")}")
                val reward = if (s.graduation.isBlank()) "毕业奖励按当前规则结算" else "毕业双方各得 ${s.graduation} 鲸币"
                Text("${if (item.optBoolean("harvested")) "✓" else "○"} 收获 → ${if (item.optBoolean("sold")) "✓" else "○"} 出售 · $reward")
                if (!student && state == "pending") Decision(busy) { task("teach", "id" to id, "accept" to it) }
                if (student && state == "active" && item.optBoolean("sold")) Button({ task("graduate", "id" to id) }, enabled = !busy) { Text("毕业") }
                if (state != "graduated") TownConfirm("解除", "解除与 ${item.optString("name")} 的师徒关系？", !busy) { task("dismiss", "id" to id) }
            }
            for (item in data.rows("rate")) {
                Text("悬赏评价：${item.optString("body")}")
                TownRow { for (stars in 1..5) TownConfirm("$stars 星", "提交 $stars 星评价？", !busy) { task("rate", "id" to item.getLong("id"), "stars" to stars) } }
            }
            Text("声誉榜", style = MaterialTheme.typography.titleMedium)
            data.rows("rank").forEachIndexed { i, row -> Text("${i + 1}. ${row.optString("name")} · ${row.optInt("score")} 分") }
        }
        "forum", "council" -> {
            val forum = topic == "forum"
            if (forum) {
                val category = TownChoice("分类", listOf("交流", "攻略", "交易", "活动").associateWith { it }, busy)
                val text = TownText("分享小镇见闻", busy)
                Button({ task("publish", "category" to category, "text" to text) }, enabled = !busy && text.isNotBlank()) { Text("发布帖子") }
            } else {
                val setting = TownChoice("议题", if (s.frontier) settings - listOf("dry", "wet") else settings, busy)
                val text = TownText("提案内容", busy)
                val value = when (setting) {
                    "notice" -> 0
                    "open" -> TownChoice("入镇", mapOf("1" to "开放", "0" to "关闭"), busy).toInt()
                    else -> TownNumber("目标值", busy)
                }
                val mins = TownNumber("投票分钟（1 至 10080）", busy, "1440")
                Button({ task("propose", "text" to text, "setting" to setting, "value" to value, "seconds" to (mins ?: 0) * 60) },
                    enabled = !busy && text.isNotBlank() && value != null && mins != null && mins in 1..10080) { Text("发起提案") }
            }
            val items = data.rows("items")
            var limit by remember(topic) { mutableIntStateOf(10) }
            for (item in items.take(limit)) key(item.getLong("id")) {
                val id = item.getLong("id")
                val open = item.optString("outcome") == "open" && item.optLong("deadline") > s.now
                HorizontalDivider()
                if (forum) Text("【${item.optString("category")}】${item.optString("name")}")
                else Text("${settings[item.optString("setting")]} ${item.optInt("val")} · ${item.label("outcome")} · ${townTime(item.getLong("deadline"))} 截止")
                Text(item.optString("body"))
                if (forum) TownRow {
                    TextButton({ task("like", "id" to id) }, enabled = !busy) { Text((if (item.optBoolean("liked")) "取消赞" else "赞") + " ${item.optInt("likes")}") }
                    TextButton({ task("bookmark", "id" to id) }, enabled = !busy) { Text(if (item.optBoolean("saved")) "取消收藏" else "收藏") }
                    TownConfirm("举报", "举报帖子 #$id？", !busy) { task("flag", "id" to id) }
                } else {
                    Text("赞成 ${item.optInt("yes")} · 反对 ${item.optInt("no")}")
                    if (open && item.isNull("choice")) TownRow {
                        for (yes in listOf(true, false)) TownConfirm(if (yes) "赞成" else "反对", "对 #$id 投票？提交后不可修改。", !busy) {
                            task("vote", "id" to id, "yes" to yes)
                        }
                    }
                    if (data.optBoolean("admin") && item.optString("outcome") == "pending") Decision(busy) { task("review", "id" to id, "accept" to it) }
                }
                val comments = item.rows(if (forum) "comments" else "discussion")
                var expanded by remember { mutableStateOf(false) }
                TextButton({ expanded = !expanded }) { Text(if (expanded) "收起" else "查看讨论与回复（${comments.size}）") }
                if (expanded) {
                    for (reply in comments) {
                        Text("${reply.optString("name")}：${reply.optString("body")}")
                        if (forum) TownConfirm("举报回复", "举报这条回复？", !busy) { task("flag", "id" to reply.getLong("id")) }
                    }
                    if (forum || open) {
                        val reply = TownText("回复", busy)
                        Button({ task(if (forum) "comment" else "discuss", "id" to id, "text" to reply) }, enabled = !busy && reply.isNotBlank()) { Text("提交回复") }
                    }
                }
            }
            if (limit < items.size) TextButton({ limit += 10 }) { Text("显示更多") }
        }
    }
}

@Composable
private fun Guild(s: CommunityResident, data: JSONObject, busy: Boolean, act: TownAct) {
    fun task(op: String, vararg args: Pair<String, Any?>) = act("community", townData("task" to townData("op" to op, *args)))
    val role = data.nullableString("role")
    val manager = role == "owner" || role == "officer"
    if (role == null) {
        val name = TownText("合作社名称", busy, 32)
        TownConfirm("创办合作社", "创办「$name」？社长无法直接退社。", !busy && name.isNotBlank()) { task("found", "name" to name) }
        for (group in data.rows("groups")) OutlinedButton({ task("apply", "id" to group.getLong("id")) }, enabled = !busy) { Text("申请加入 ${group.optString("name")}") }
        return
    }
    Text("我的身份 · ${data.label("role")}")
    if (role != "owner") TownConfirm(if (role == "pending") "撤回申请" else "退出合作社", "确认取消当前成员资格或申请？", !busy) { task("leave") }
    val g = data.optJSONObject("detail") ?: return
    Text("${g.optString("name")} · 公款 ${g.optLong("funds")} 鲸币")
    val members = g.rows("members")
    for (m in members) key(m.getString("id")) {
        val other = m.getString("id")
        Text("${m.optString("name")} · ${m.label("role")}")
        if (m.optString("role") == "pending" && manager) Decision(busy) { task("admit", "other" to other, "accept" to it) }
        else if (role == "owner" && other != s.me) {
            val promote = m.optString("role") == "member"
            TextButton({ task("officer", "other" to other, "enable" to promote) }, enabled = !busy) { Text(if (promote) "任命理事" else "转为社员") }
        }
    }
    val local = !s.frontier || s.venue != null
    if (s.frontier) Text("资金和作物在传送塔或村集市办理，拨款双方须在同一地点。存入的作物只能原地取回。")
    val amount = TownNumber("资金数额", busy || !local)
    val valid = local && !busy && amount != null && amount in 1..1000000000
    TownConfirm("捐款", "向合作社捐款 $amount 鲸币？", valid && (amount ?: 0) <= s.coins) { task("fund", "amount" to amount) }
    if (role == "owner") {
        val recipients = members.filter { it.optString("role") != "pending" }.associate { it.getString("id") to "${it.optString("name")} · ${it.getString("id").takeLast(5)}" }
        val other = TownChoice("拨款对象", recipients, busy)
        TownConfirm("拨款", "向 ${recipients[other]} 拨款 $amount 鲸币？", valid && other.isNotBlank() && (amount ?: 0) <= g.optLong("funds")) {
            task("payout", "other" to other, "amount" to amount)
        }
    }
    HorizontalDivider()
    Text("公共仓库", style = MaterialTheme.typography.titleMedium)
    if (local) CommunityBatch(s, busy)?.let { batch ->
        TownConfirm("存入公仓", "存入后仅社长和理事可以取出。", !busy) { task("deposit", "batch" to batch.id) }
    }
    for (stock in g.rows("stock")) {
        val venue = stock.nullableString("venue_id")
        Text("${s.crops[stock.optInt("crop")]} × ${stock.optInt("quantity", 1)} · ${townTime(stock.getLong("expires"))} 到期 · ${venue.orEmpty()}")
        if (manager) TextButton({ task("withdraw", "batch" to stock.getString("id")) },
            enabled = !busy && s.free && local && (!s.frontier || s.venue == venue)) { Text("取出") }
    }
    if (manager) {
        val crop = TownChoice("任务作物", s.crops.mapKeys { it.key.toString() }, busy)
        val count = TownNumber(if (s.frontier) "目标份数（1 至 1000）" else "目标批数（1 至 1000）", busy)
        Button({ task("goal", "crop" to crop.toInt(), "count" to count) }, enabled = !busy && crop.isNotBlank() && count != null && count in 1..1000) { Text("发起集体任务") }
    }
    for (goal in g.rows("goals")) key(goal.getLong("id")) {
        val crop = goal.getInt("crop")
        Text("${s.crops[crop]} · ${goal.optInt("done")}/${goal.optInt("needed")}")
        val remaining = goal.optInt("needed") - goal.optInt("done")
        if (local && remaining > 0) CommunityBatch(s, busy, crop, remaining)?.let { batch ->
            TownConfirm("贡献作物", "消耗一批${s.crops[crop]}用于集体任务？", !busy) {
                task("contribute", "id" to goal.getLong("id"), "batch" to batch.id)
            }
        }
    }
    for (line in g.rows("journal")) {
        val item = line.optJSONObject("item")?.let { s.crops[it.optInt("crop")] }
        Text("${line.nullableString("name") ?: "系统"} · ${line.label("op")} ${item ?: line.optLong("delta")} · 余 ${line.optLong("balance")}", color = chatMuted)
    }
}
