package com.blueorca.home

import androidx.compose.material3.Button
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import org.json.JSONObject
import kotlin.math.abs

private val items = mapOf(
    "wood" to "木材", "stone" to "石材", "herb" to "香草", "iron_ore" to "铁矿",
    "bread" to "面包", "fisher_meal" to "鱼饭", "pumpkin_soup" to "南瓜汤",
    "fish" to "鱼", "milk" to "牛奶", "egg" to "鸡蛋", "flour" to "面粉",
    "rice" to "大米", "tofu" to "豆腐", "cotton_thread" to "棉线", "sugar" to "糖",
    "plank" to "木板", "iron_ingot" to "铁锭",
    "levitating_cart" to "悬浮货车", "rune_ferry" to "魔纹渡舟",
)

internal fun frontierItemName(item: String, catalog: JSONObject? = null): String =
    items[item] ?: item.removePrefix("crop:").toIntOrNull()?.let { id ->
        catalog?.rows("crops")?.firstOrNull { it.optInt("id") == id }?.optString("name")
    } ?: item

private fun label(item: String, catalog: JSONObject? = null) = frontierItemName(item, catalog)

@Composable
internal fun FrontierWorkStatus(state: JSONObject, busy: Boolean, act: TownAct) {
    val work = state.optJSONObject("work")
    if (work != null) {
        val job = when (work.optString("type")) {
            "work.fish" -> "钓鱼"
            "farm.till" -> "开田"
            "farm.ditch" -> "挖渠"
            "home.assist", "village.project.assist" -> "协助施工"
            else -> "采集${label(work.optString("item"))}"
        }
        Text("正在$job · 离开作业地点会中断")
        Button({ act("work.stop", townData("work_id" to work.getString("work_id"))) },
            enabled = !busy && !work.isNull("work_id")) { Text("停止作业") }
    } else Text("点选地图上的资源、水面或空地进行作业。")
    state.optJSONObject("food_effect")?.let {
        Text("${label(it.optString("item"))} 生效至 ${it.optString("expires_at")}")
    }
    val meals = state.rows("inventory").filter { it.optString("item") in setOf("bread", "fisher_meal", "pumpkin_soup") }
    for (batch in meals.distinctBy { it.optString("item") }) {
        val item = batch.getString("item")
        val bonus = when (item) {
            "bread" -> "伐木、采石减时 10%"
            "fisher_meal" -> "钓鱼减时 15%"
            else -> "开田、挖渠减时 15%"
        }
        Button({ act("food.eat", townData("batch_id" to batch.getString("id"))) }, enabled = !busy) {
            Text("吃${label(item)} · $bonus" + if (state.isNull("food_effect")) "" else "（替换已有增益）")
        }
    }
}

@Composable
internal fun FrontierSite(target: FrontierTarget, state: JSONObject, village: JSONObject?, busy: Boolean, act: TownAct) {
    val place = state.getJSONObject("location")
    val (x, y) = target.x to target.y
    val dx = place.getInt("x") - x
    val dy = place.getInt("y") - y
    val adjacent = abs(dx) + abs(dy) == 1
    val idle = !busy && state.isNull("work")
    val pos = townData("x" to x, "y" to y)
    target.resource?.let { node ->
        val taken = node.optBoolean("working")
        Button({ act("work.gather", pos.put("generation", node.getLong("generation"))) },
            enabled = idle && adjacent && !taken && !node.isNull("generation")) {
            Text("采集${label(node.optString("item"))}" + when {
                taken -> " · 已有人采集"
                !adjacent -> " · 请站在上下左右相邻格"
                else -> ""
            })
        }
    }
    if (target.tile in 3..4) {
        Button({ act("work.fish", pos) }, enabled = idle && adjacent) {
            Text(if (adjacent) "钓鱼" else "钓鱼 · 请先到相邻岸边")
        }
    }
    val home = target.home
    if (home != null && !home.isNull("project_id") && home.optString("owner") != state.optString("resident_id")) {
        Button({ act("home.assist", townData("project_id" to home.getString("project_id"))) },
            enabled = idle && (adjacent || dx == 0 && dy == 0)) { Text("协助扩建家园") }
    }
    if (!state.isNull("home") || home != null || target.farm != null || target.tile in 3..4) return
    val near = abs(dx - dx.coerceIn(-3, 2)) + abs(dy - dy.coerceIn(-3, 2)) <= 1
    var plan by remember(x, y) { mutableStateOf(false) }
    TextButton({ plan = !plan }) { Text(if (plan) "收起选址" else "在此规划首宅") }
    if (plan) {
        val stock = state.rows("inventory").groupBy { it.optString("item") }
        fun count(key: String) = stock[key].orEmpty().sumOf { it.optInt("quantity") }
        Text("6×6 家园 · 左上角 ${x-3},${y-3} · 门 $x,${y+3}")
        Text("木材 ${count("wood")}/40 · 石材 ${count("stone")}/20")
        if (!near) Text("请先走到宅地内或紧邻宅地。")
        FrontierBuildingPermit(state, village, "build", x, y, 6, x, idle && near, act) { permit ->
            Button({
                act("home.build", townData("cx" to x, "cy" to y).apply { if (permit != null) put("permit_id", permit) })
            }, enabled = idle && near && count("wood") >= 40 && count("stone") >= 20) { Text("消耗材料建造首宅") }
        }
    }
}

@Composable
internal fun FrontierBuildingPermit(state: JSONObject, village: JSONObject?, purpose: String, x: Int, y: Int,
    side: Int, door: Int, enabled: Boolean, act: TownAct, build: @Composable (String?) -> Unit) {
    val rect = townData("purpose" to purpose, "x1" to x-side/2, "y1" to y-side/2,
        "x2" to x+side/2-1, "y2" to y+side/2-1, "door_x" to door)
    val permit = village?.rows("permits")?.firstOrNull { row ->
        row.optString("applicant") == state.optString("resident_id") &&
            row.optString("purpose") == purpose && listOf("x1","y1","x2","y2","door_x").all { row.optInt(it) == rect.getInt(it) }
    }
    when {
        permit == null -> {
            TextButton({ act("village.permit.request", rect) }, enabled = enabled) { Text("若在村内，先申请建房许可") }
            if (purpose == "build") build(null)
        }
        permit.optBoolean("approved") -> {
            Text("建房许可已批准")
            build(permit.getString("id"))
        }
        else -> Text("等待村长批准此地块")
    }
}

@Composable
internal fun FrontierWorkbench(data: JSONObject, state: JSONObject, catalog: JSONObject?, busy: Boolean, act: TownAct) {
    val venue = data.optString("venue_id").takeUnless { it.isBlank() || it == "null" }
    val jobs = data.rows("jobs")
    val running = jobs.any { it.optString("status") == "running" }
    var open by remember { mutableStateOf(false) }
    TextButton({ open = !open }) { Text("加工与烹饪 · ${jobs.size} 笔作业" + if (open) " · 收起" else " · 展开") }
    if (!open) return
    for (job in jobs) {
        val item = label(job.getString("item"))
        val site = job.getString("venue_id")
        when {
            job.optString("status") == "running" -> Text("$item · $site · 预计 ${job.optString("finishes_at")} 完成")
            venue != site -> Text("$item · 请回 $site 领取")
            else -> Button({ act("processing.claim", townData("venue_id" to site, "job_id" to job.getString("id"))) },
                enabled = !busy) { Text("领取$item") }
        }
    }
    if (venue == null) Text("请到传送塔或开放的村集市开工。")
    val stock = state.rows("inventory").groupBy { it.optString("item") }
    for (recipe in data.rows("recipes")) {
        val item = recipe.getString("item")
        val needs = mutableMapOf(recipe.getString("ingredient") to recipe.getInt("quantity"))
        if (!recipe.isNull("second_ingredient")) {
            val second = recipe.getString("second_ingredient")
            needs[second] = (needs[second] ?: 0) + 1
        }
        fun count(id: String) = stock[id].orEmpty().sumOf { it.optInt("quantity") }
        Text(needs.entries.joinToString(" · ") { (id, qty) -> "${label(id, catalog)} ${count(id)}/$qty" })
        Button({ act("processing.start", townData("venue_id" to requireNotNull(venue), "recipe" to item)) },
            enabled = !busy && !running && venue != null && needs.all { count(it.key) >= it.value }) {
            Text("${if (recipe.optBoolean("cooked")) "烹饪" else "加工"}${label(item)} · 基础 ${recipe.optInt("minutes")} 分钟")
        }
    }
}

@Composable
internal fun FrontierLivestock(data: JSONObject, catalog: JSONObject?, busy: Boolean, act: TownAct) {
    val access = data.optJSONObject("access") ?: return
    val enabled = !busy && access.optBoolean("at_site")
    val facilities = data.rows("facilities").associateBy { it.getString("kind") }
    var open by remember { mutableStateOf(false) }
    TextButton({ open = !open }) { Text("家园养殖 · 门外 ${access.optInt("x")},${access.optInt("y")} 办理") }
    if (!open) return
    for (spec in data.rows("catalog")) {
        val kind = spec.getString("kind")
        val name = when (kind) { "chicken_coop" -> "鸡舍"; "cow_barn" -> "牛栏"; else -> kind }
        val facility = facilities[kind]
        val args = townData("kind" to kind)
        Text("$name · ${label(spec.getString("feed"), catalog)} → ${label(spec.getString("item"))} × ${spec.getInt("quantity")} · 基础 ${spec.getInt("minutes")} 分钟")
        when (facility?.optString("status")) {
            null -> Button({ act("livestock.build", args) }, enabled = enabled) {
                Text("建造$name · ${spec.getInt("wood")} 木材、${spec.getInt("stone")} 石材")
            }
            "idle", "expired" -> Button({ act("livestock.feed", args) }, enabled = enabled) {
                Text(if (facility.optString("status") == "expired") "产物已过期，重新投料" else "投料")
            }
            "running" -> Text("养殖中 · ${facility.optString("finishes_at")} 完成")
            "ready" -> Button({ act("livestock.claim", args.put("round_id", facility.getString("round_id"))) },
                enabled = enabled) { Text("领取${label(facility.getString("item"))}") }
        }
    }
}
