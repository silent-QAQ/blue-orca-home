package com.blueorca.home

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.layout.Box
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.KeyboardType
import org.json.JSONObject
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter

private val townClock = DateTimeFormatter.ofPattern("MM-dd HH:mm").withZone(ZoneId.systemDefault())
internal fun townTime(seconds: Long): String = townClock.format(Instant.ofEpochSecond(seconds))

@Composable
internal fun TownChoice(title: String, choices: Map<String, String>, busy: Boolean): String {
    var choice by remember(title) { mutableStateOf("") }
    var open by remember { mutableStateOf(false) }
    val current = choice.takeIf { it in choices } ?: choices.keys.firstOrNull().orEmpty()
    Box {
        OutlinedButton({ open = true }, enabled = !busy && choices.isNotEmpty()) { Text("$title · ${choices[current] ?: "暂无"} ▾") }
        DropdownMenu(open, { open = false }) {
            for ((id, label) in choices) DropdownMenuItem(text = { Text(label) }, onClick = { choice = id; open = false })
        }
    }
    return current
}

@Composable
internal fun TownNumber(label: String, busy: Boolean, initial: String = ""): Int? {
    var text by remember(label, initial) { mutableStateOf(initial) }
    OutlinedTextField(text, { if (it.length <= 10 && it.all(Char::isDigit)) text = it }, Modifier.fillMaxWidth(),
        enabled = !busy, singleLine = true, label = { Text(label) }, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number))
    return text.toIntOrNull()
}

@Composable
internal fun ChooseBatch(s: TownSnapshot, busy: Boolean, crop: Int? = null): TownBatch? {
    val bag = s.map.bag.filter { (crop == null || it.crop == crop) && it.expires > s.map.now }
    if (bag.isEmpty()) { Text("仓库中暂无可用作物。", color = chatMuted); return null }
    val id = TownChoice("仓库", bag.associate { it.id to "${s.map.crops[it.crop]?.name} · ${townTime(it.expires)} 到期 · ${it.id.takeLast(4)}" }, busy)
    return bag.find { it.id == id }
}

@Composable
internal fun TownMarket(s: TownSnapshot, data: JSONObject, busy: Boolean, act: TownAct, before: Long?, page: (Long?) -> Unit) {
    fun trade(op: String, vararg args: Pair<String, Any?>) = act("market", townData("order" to townData("op" to op, *args)))
    fun crop(item: JSONObject) = s.map.crops[item.optInt("crop")]?.name.orEmpty()
    Text("手续费 ${data.optInt("fee_bp") / 100.0}% · 出价冻结全额，成交或撤单后请及时领取，保鲜期不延长。", color = chatMuted)
    for (d in data.rows("deliveries")) {
        Button({ trade("claim", "id" to d.getLong("id")) }, enabled = !busy && s.map.bag.size < 100) {
            Text("领取${crop(d)} · ${townTime(d.getLong("expires"))} 前")
        }
    }
    var listing by remember { mutableStateOf(false) }
    TextButton({ listing = !listing }, enabled = !busy) { Text(if (listing) "收起挂牌" else "＋ 出售仓库作物") }
    if (listing) ChooseBatch(s, busy)?.let { batch ->
        val auction = TownChoice("方式", mapOf("buy" to "一口价", "bid" to "拍卖"), busy) == "bid"
        val price = TownNumber(if (auction) "起拍价" else "售价", busy)
        val minutes = TownNumber("挂牌分钟（1 至 1440）", busy, "10")
        val span = (minutes?.takeIf { it in 1..1440 } ?: 0) * 60
        val fresh = s.map.now + span < batch.expires
        if (!fresh) Text("请缩短挂牌时间，截止时间必须早于作物过期时间。")
        TownConfirm("挂牌", "以 $price 鲸币${if (auction) "起拍" else "出售"}${s.map.crops[batch.crop]?.name}，持续 $minutes 分钟。",
            !busy && span > 0 && fresh && price != null && price in 1..1000000000) {
            trade("list", "batch" to batch.id, "price" to price, "seconds" to span, "auction" to auction)
        }
    }
    val orders = data.rows("items")
    if (before != null) TextButton({ page(null) }, enabled = !busy) { Text("回到最新挂牌") }
    if (orders.isEmpty()) Text("本页暂无在售作物。")
    for (order in orders) key(order.getLong("id")) {
        val id = order.getLong("id")
        val price = order.getInt("price")
        val bidder = order.nullableString("bidder")
        val me = s.map.self.id
        val auction = order.getBoolean("auction")
        HorizontalDivider()
        Text("${crop(order)} · ${if (auction) "拍卖" else "一口价"} $price 鲸币 · ${order.optString("name")}")
        Text("#${id} · ${townTime(order.getLong("deadline"))} 截止 · ${townTime(order.getLong("expires"))} 到期", color = chatMuted)
        when {
            order.getString("seller") == me -> if (bidder == null) {
                TextButton({ trade("cancel", "id" to id) }, enabled = !busy) { Text("撤单") }
            } else Text("已有出价")
            bidder == me -> Text("你当前领先")
            auction -> {
                val minimum = price + if (bidder == null) 0 else 1
                val offer = TownNumber("出价（最低 $minimum）", busy, minimum.toString())
                TownConfirm("出价并冻结", "为 #$id 冻结 $offer 鲸币？", !busy && offer != null && offer in minimum..1000000000 && offer <= s.coins) {
                    trade("bid", "id" to id, "price" to offer)
                }
            }
            else -> TownConfirm("购买", "支付 $price 鲸币购买 #$id ${crop(order)}？", !busy && s.coins >= price) {
                trade("buy", "id" to id, "price" to price)
            }
        }
    }
    if (orders.size == 50) Button({ page(orders.last().getLong("id")) }, enabled = !busy) { Text("下一页") }
    Text("我的近期订单", style = MaterialTheme.typography.titleMedium)
    for (m in data.rows("mine")) {
        val state = when (m.optString("state")) {
            "open" -> if (m.optBoolean("leading")) "冻结中" else "进行中"
            "sold" -> "已成交"; "returned" -> "已退回"; else -> "已过期"
        }
        Text("#${m.optLong("id")} · ${crop(m)} · ${m.optLong("price")} 鲸币 · $state")
    }
}
