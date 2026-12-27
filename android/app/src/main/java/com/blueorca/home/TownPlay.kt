package com.blueorca.home

import android.os.SystemClock
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import org.json.JSONObject

private val directions = mapOf("←" to GridPoint(-1, 0), "↑" to GridPoint(0, -1),
    "↓" to GridPoint(0, 1), "→" to GridPoint(1, 0))
private val land = mapOf(0 to "草地", 1 to "沙地", 2 to "泥土", 5 to "石板路", 7 to "浅沟渠")

@Composable
internal fun TownRow(content: @Composable RowScope.() -> Unit) {
    Row(Modifier.horizontalScroll(rememberScrollState()), Arrangement.spacedBy(6.dp),
        Alignment.CenterVertically, content)
}

@Composable
internal fun TownPlay(base: String, sprites: TownSprites, s: TownSnapshot, busy: Boolean, act: (String, JSONObject) -> Unit) {
    val world = s.map
    val pos = world.self.position
    val room = world.room
    var selected by remember(pos) { mutableStateOf(pos) }
    var now by remember(world) { mutableLongStateOf(world.now) }
    LaunchedEffect(world) {
        val start = SystemClock.elapsedRealtime()
        while (true) {
            delay(1000)
            now = world.now + (SystemClock.elapsedRealtime() - start) / 1000
        }
    }
    TownCanvas(base, sprites, s, selected, now) { if (!busy && pos.near(it)) selected = it }
    TownRow {
        Text("移动")
        for ((arrow, d) in directions) {
            OutlinedButton(enabled = !busy, onClick = {
                val move = JSONObject().put("dx", d.x).put("dy", d.y)
                // 家园内部是像素画布，不提供角色行走或室内交互。
                if (room == null) act("step", move)
            }) { Text(arrow) }
        }
    }
    if (room != null) {
        Text("旧版室内状态已停用。请在家园页面绘制和恢复像素画布。", color = chatMuted)
        return
    }
    TownRow {
        Text("选地")
        FilterChip(pos == selected, { selected = pos }, { Text("脚下") }, enabled = !busy)
        for ((arrow, d) in directions) {
            val next = GridPoint(pos.x + d.x, pos.y + d.y)
            FilterChip(next == selected, { selected = next }, { Text(arrow) },
                enabled = !busy && next.x in 0..9999 && next.y in 0..9999)
        }
    }
    val fields = world.self.fields
    val field = fields[selected]
    val current = world.terrain.optInt(selected.key, 0)
    val own = selected.inPlot(world.self.origin)
    val title = when {
        !own -> "地皮外"
        field == null -> land[current]
        field.wet -> "水田"
        else -> "旱田"
    }
    Text("${selected.key} · $title · 已开垦 ${fields.size}/8")
    if (!own) Text("我的地皮：${world.self.origin.key} 起，向右、向下各 16 格。", color = chatMuted)
    else if (fields.isEmpty()) Text("点选脚下或相邻地块，开田后选种。成熟后收获，可直接出售或到市场挂牌。", color = chatMuted)
    if (own && field == null) {
        if (current == 0 && fields.size < 8) TownRow {
            for (wet in listOf(false, true)) {
                val cost = world.economy.getInt(if (wet) "wet" else "dry")
                Button({ act("till", selected.payload().put("wet", wet)) }, enabled = !busy && s.coins >= cost) {
                    Text("开${if (wet) "水田" else "旱田"} −$cost")
                }
            }
        }
        TownRow {
            Text("改造")
            for ((id, name) in land) {
                val price = world.costs.optInt("$current,$id", -1)
                if (price >= 0 && id != current) OutlinedButton(
                    { act("landscape", selected.payload().put("tile", id)) }, enabled = !busy && s.coins >= price,
                ) { Text("$name −$price") }
            }
        }
    } else if (field != null && field.crop == null) {
        val choices = world.crops.values.filter { it.wet == field.wet }
        var cropId by remember(field.wet) { mutableIntStateOf(choices.firstOrNull()?.id ?: -1) }
        var open by remember { mutableStateOf(false) }
        world.crops[cropId]?.let { c ->
            Box {
                OutlinedButton({ open = true }, enabled = !busy) { Text("${c.name} · ${c.seconds} 秒 · 售 ${c.price * c.multiplier} ▾") }
                DropdownMenu(open, { open = false }) {
                    for (crop in choices) DropdownMenuItem(
                        text = { Text("${crop.name} · 种 ${crop.seed} · 售 ${crop.price * crop.multiplier} · ${crop.seconds} 秒") },
                        onClick = { cropId = crop.id; open = false },
                    )
                }
            }
            Button({ act("sow", selected.payload().put("crop", c.id)) }, enabled = !busy && s.coins >= c.seed) {
                Text("播种 −${c.seed}")
            }
        }
    } else if (field?.crop != null) {
        val remaining = field.ready - now
        Button({ act("harvest", selected.payload()) }, enabled = !busy && remaining <= 0 && world.bag.size < 100) {
            Text("${world.crops[field.crop]?.name} · " + if (remaining > 0) "$remaining 秒后成熟" else "收获")
        }
    }
    Text("今日双倍：" + world.crops.values.filter { it.multiplier == 2 }.joinToString("、") { it.name })
    Text("仓库 ${world.bag.size}/100 · 今日收入 ${world.income}/${world.economy.optLong("daily_cap")}")
    if (world.bag.size >= 100) Text("仓库已满，请先出售或转存作物。")
    for (batch in world.bag) {
        val crop = world.crops[batch.crop] ?: continue
        val left = batch.expires - now
        val capped = world.income + crop.price.toLong() * crop.multiplier > world.economy.getLong("daily_cap")
        OutlinedButton({ act("sell", JSONObject().put("batch", batch.id)) }, enabled = !busy && left > 0 && !capped) {
            Text("出售${crop.name} +${crop.price * crop.multiplier} · " + if (left <= 0) "已过期" else if (capped) "超出今日额度" else "剩余 $left 秒")
        }
    }
}
