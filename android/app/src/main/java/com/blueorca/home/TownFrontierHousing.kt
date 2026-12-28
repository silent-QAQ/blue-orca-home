package com.blueorca.home

import androidx.compose.material3.*
import androidx.compose.runtime.*
import org.json.JSONObject

@Composable
internal fun FrontierExpansion(state: JSONObject, village: JSONObject?, busy: Boolean,
    preview: (Int, Int, (JSONObject) -> Unit) -> Unit, perform: (String, JSONObject, Long) -> Unit) {
    val construction = state.optJSONObject("home")?.optJSONObject("construction")
    if (construction != null) {
        val minutes = (construction.getLong("remaining_work_ms") + 59_999L) / 60_000L
        Text("正在扩建至 ${construction.getInt("level")} 级 · 施工速度 ${construction.getInt("effective_rate_percent")}% · 剩余基础工时 $minutes 分钟")
        return
    }
    if (!state.isNull("work")) {
        Text("请先完成或停止现场作业，再开始扩建。")
        return
    }
    var open by remember { mutableStateOf(false) }
    TextButton({ open = !open }) { Text(if (open) "收起扩建" else "规划家园扩建") }
    if (!open) return
    var left by remember { mutableIntStateOf(1) }
    var up by remember { mutableIntStateOf(1) }
    var plan by remember(left, up, state.getLong("revision")) { mutableStateOf<JSONObject?>(null) }
    Text("每级增加两行、两列，请在自宅附近预览。")
    TownRow {
        for (n in 0..2) FilterChip(left == n, { left = n }, { Text("左$n 右${2-n}") }, enabled = !busy)
    }
    TownRow {
        for (n in 0..2) FilterChip(up == n, { up = n }, { Text("上$n 下${2-n}") }, enabled = !busy)
    }
    Button({ plan = null; preview(left, up) { plan = it } }, enabled = !busy) { Text("检查占地与费用") }
    val p = plan ?: return
    val cost = p.getJSONObject("cost")
    val side = p.getInt("size")
    Text("扩建至 $side×$side · 入口 ${p.getInt("door_x")},${p.getInt("door_y")}")
    Text("木材 ${cost.getInt("wood")} · 石材 ${cost.getInt("stone")} · ${cost.getInt("coins")} 鲸币 · 基础 ${p.getInt("base_hours")} 人时")
    if (!p.optBoolean("feasible")) {
        Text("有 ${p.optJSONArray("conflicts")?.length()} 处占地冲突，请调整方向。")
        return
    }
    val act: TownAct = { type, args -> perform(type, args, p.getLong("revision")) }
    val start: @Composable (String?) -> Unit = { permit ->
        Button({
            val args = townData("expand_left" to p.getInt("expand_left"), "expand_up" to p.getInt("expand_up"))
            if (permit != null) args.put("permit_id", permit)
            act("home.expand", args)
        }, enabled = !busy) { Text("确认扣费并开工") }
    }
    if (p.optBoolean("permit_required")) {
        FrontierBuildingPermit(state, village, "expand", p.getInt("cx"), p.getInt("cy"), side,
            p.getInt("door_x"), !busy, act, start)
    } else start(null)
}

@Composable
private fun LeaseQuote(offer: JSONObject, contract: String?, busy: Boolean, act: TownAct) {
    val owner = offer.getString("owner")
    val version = offer.getLong("version")
    val max = offer.getInt("max_days")
    var days by remember(owner, version, contract) { mutableStateOf("1") }
    val count = days.toIntOrNull()?.takeIf { it in 1..max }
    val daily = offer.getLong("daily")
    Text("房主 $owner · 每天 $daily 鲸币")
    OutlinedTextField(days, { days = it.filter(Char::isDigit).take(2) },
        label = { Text("租期（1～$max 天）") }, singleLine = true, enabled = !busy)
    if (count != null) {
        val total = count * daily
        Button({
            val args = townData("days" to count, "version" to version)
            if (contract == null) act("rental.sign", args.put("owner", owner))
            else act("rental.renew", args.put("id", contract))
        }, enabled = !busy) {
            Text(if (contract == null) "预付 $total 鲸币并绑定回家地点" else "申请续租 · 房主确认时扣 $total 鲸币")
        }
    }
}

@Composable
private fun HostQuote(offer: JSONObject?, busy: Boolean, act: TownAct) {
    val version = offer?.optLong("version")
    var rent by remember(version) { mutableStateOf((offer?.optInt("daily") ?: 10).toString()) }
    var limit by remember(version) { mutableStateOf((offer?.optInt("max_days") ?: 7).toString()) }
    val daily = rent.toIntOrNull()?.takeIf { it in 0..1_000_000 }
    val days = limit.toIntOrNull()?.takeIf { it in 1..30 }
    Text("出租自己的家园 · 改价不影响已签合同")
    OutlinedTextField(rent, { rent = it.filter(Char::isDigit).take(7) },
        label = { Text("每日鲸币（0～1000000）") }, singleLine = true, enabled = !busy)
    OutlinedTextField(limit, { limit = it.filter(Char::isDigit).take(2) },
        label = { Text("最长租期（1～30 天）") }, singleLine = true, enabled = !busy)
    TownRow {
        Button({ act("rental.offer", townData("daily" to daily, "max_days" to days, "enabled" to true)) },
            enabled = !busy && daily != null && days != null) { Text("发布报价") }
        if (offer != null && offer.optBoolean("enabled")) {
            TextButton({ act("rental.offer", townData("daily" to offer.getInt("daily"),
                "max_days" to offer.getInt("max_days"), "enabled" to false)) }, enabled = !busy) { Text("下架") }
        }
    }
}

@Composable
internal fun FrontierRentals(data: JSONObject, state: JSONObject, busy: Boolean, act: TownAct) {
    val me = state.getString("resident_id")
    val contracts = data.rows("contracts").filter { it.isNull("closed_ms") }
    val door = data.optJSONObject("door_offer")
    var open by remember(me) { mutableStateOf(false) }
    TextButton({ open = !open }) { Text("住房租赁 · ${contracts.size} 段租约" + if (door != null) " · 门口有房源" else "") }
    if (!open) return
    val own = data.optJSONObject("own_offer")
    if (!state.isNull("home")) HostQuote(own, busy, act)
    if (contracts.none { it.optString("tenant") == me }) {
        when {
            door == null -> Text("站在出租住宅门口，可在这里查看报价并签约。")
            door.getInt("occupied") >= door.getInt("capacity") -> Text("当前住宅已住满")
            else -> LeaseQuote(door, null, busy, act)
        }
    }
    val requests = data.rows("renewal_requests").associateBy { it.getString("rental") }
    var ending by remember(me) { mutableStateOf<String?>(null) }
    for (row in contracts.filter { it.isNull("predecessor") }) key(row.getString("id")) {
        val id = row.getString("id")
        val tenant = row.getString("tenant")
        val next = contracts.firstOrNull { it.optString("predecessor") == id }
        val request = requests[id]
        val end = (next ?: row).getLong("end_ms")
        val until = java.text.SimpleDateFormat("yyyy-MM-dd HH:mm", java.util.Locale.CHINA).format(java.util.Date(end))
        ChatCard {
            Text(if (tenant == me) "房主 ${row.getString("owner")}" else "房客 $tenant")
            Text("到期 $until · 本期 ${row.getLong("total")} 鲸币")
            if (next != null) Text("已续租 · 下期 ${next.getLong("total")} 鲸币")
            if (tenant == me) {
                val bound = row.optBoolean("bound")
                TextButton({ act("rental.bind", townData("bound" to !bound)) }, enabled = !busy) {
                    Text(if (bound) "解除回家地点绑定" else "设为回家地点")
                }
                if (request != null && next == null) Text("已申请续租 ${request.getInt("days")} 天，再次申请会替换原请求。")
                if (next == null) data.optJSONObject("renewal_offer")?.let { LeaseQuote(it, id, busy, act) }
            } else if (request != null && next == null) {
                if (own != null && own.optBoolean("enabled") && own.getLong("version") == request.getLong("version")) {
                    val days = request.getInt("days")
                    Button({ act("rental.confirm", townData("id" to id, "request_id" to request.getString("id"))) },
                        enabled = !busy) { Text("确认续租 $days 天 · ${days * own.getLong("daily")} 鲸币") }
                } else Text("报价已变，请房客重新申请。")
            }
            TextButton({ ending = id }, enabled = !busy) { Text("提前解约") }
            if (ending == id) AlertDialog(onDismissRequest = { ending = null },
                title = { Text("确认提前解约？") },
                text = { Text("按已住时间结算，剩余租金和未开始的续租款退给房客。") },
                confirmButton = { TextButton({ ending = null; act("rental.end", townData("id" to id)) },
                    enabled = !busy) { Text("确认解约") } },
                dismissButton = { TextButton({ ending = null }) { Text("取消") } })
        }
    }
}
