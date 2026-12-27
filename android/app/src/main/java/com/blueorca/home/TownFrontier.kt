package com.blueorca.home

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.layout.Row
import androidx.compose.material3.Button
import androidx.compose.material3.FilterChip
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import org.json.JSONObject

internal data class FrontierHelp(
    val feed: JSONObject,
    val orders: JSONObject,
    val workbench: JSONObject,
    val production: JSONObject,
    val tasks: JSONObject,
)
internal data class FrontierMarket(val official: JSONObject?, val venue: JSONObject)

@Composable
internal fun FrontierJoin(data: JSONObject, busy: Boolean, custom: Boolean, join: (String, String) -> Unit) {
    Text(if (custom) "选择世界和出生塔，使用已发布的形象。" else "选择世界和出生塔，使用默认形象。")
    var worldId by rememberSaveable { mutableStateOf("") }
    val worlds = data.rows("worlds")
    val current = worlds.firstOrNull { it.optString("id") == worldId } ?: worlds.firstOrNull()
    if (current == null) Text("暂无开放世界")
    TownRow {
        for (world in worlds) FilterChip(world == current, { worldId = world.getString("id") },
            { Text(world.optString("name")) }, enabled = !busy)
    }
    current?.let { world ->
        TownRow {
            for (tower in world.rows("towers")) Button({ join(world.getString("id"), tower.getString("id")) },
                enabled = !busy) { Text(tower.optString("name")) }
        }
    }
}

@Composable
internal fun FrontierHelpPanel(
    me: String,
    data: FrontierHelp,
    busy: Boolean,
    act: TownAct,
    taskAct: TownAct = act,
) {
    val venue = data.orders.optString("venue_id").takeUnless { it.isBlank() || it == "null" }
    val productionVenue = data.production.optString("venue_id").takeUnless { it.isBlank() || it == "null" }
    val local = data.orders.rows("available").map { it.optString("id") }.toSet()
    val income = data.orders.optJSONObject("income")
    val recipes = data.workbench.rows("recipes").filter { !it.optBoolean("cooked") && it.isNull("second_ingredient") }
    val plans = data.production.rows("plans")
    val tasks = data.tasks.rows("tasks")
    val names = mapOf("flour" to "面粉", "rice" to "大米", "tofu" to "豆腐", "cotton_thread" to "棉线",
        "sugar" to "糖", "plank" to "木板", "iron_ingot" to "铁锭")
    fun name(order: JSONObject) = order.optString("recipe").let { names[it] ?: it }
    Text("Agent 作业状态")
    if (tasks.isEmpty()) Text("当前没有进行中的工作或待领取成品。")
    for (task in tasks) ChatCard {
        val kind = when (task.optString("kind")) {
            "gathering" -> "采集"
            "farm_work" -> "农田施工"
            "crop" -> "作物"
            "fishing" -> "钓鱼"
            "processing" -> "加工"
            "production" -> "制造"
            "commission_work", "commission" -> "代工"
            "livestock" -> "养殖"
            "home_construction", "public_construction" -> "建造"
            else -> task.optString("kind")
        }
        val status = when (task.optString("status")) {
            "running", "growing" -> "进行中"
            "ready", "done" -> "可处理"
            "open" -> "等待接单"
            "needs_water" -> "缺水"
            "flooded" -> "积水"
            "expired" -> "已过期"
            else -> task.optString("status")
        }
        Text("$kind · $status")
        task.optJSONObject("details")?.let { details ->
            val x = details.optInt("x", Int.MIN_VALUE)
            val y = details.optInt("y", Int.MIN_VALUE)
            if (x != Int.MIN_VALUE && y != Int.MIN_VALUE) Text("位置：$x, $y")
            details.optString("item").takeIf { it.isNotBlank() && it != "null" }?.let { Text("物品：$it") }
        }
        task.optJSONObject("next_action")?.let { next ->
            val type = next.optString("type")
            val label = when (type) {
                "farm.harvest" -> "采收作物"
                "processing.claim" -> "领取加工品"
                "production.claim" -> "领取制造品"
                "livestock.claim" -> "领取养殖产物"
                "commission.claim" -> "领取代工成品"
                else -> "处理已完成工作"
            }
            val args = next.optJSONObject("args") ?: JSONObject()
            Button({ taskAct(type, args) }, enabled = !busy && type.isNotBlank()) { Text(label) }
        }
    }
    Text("代工求助 · 到指定工作台办理")
    if (income != null) Text("今日悬赏与代工：已得 ${income.optLong("earned")} + 已预留 ${income.optLong("reserved")} / ${income.optLong("cap")} 鲸币")
    val posts = data.feed.rows("posts")
    if (posts.isEmpty()) Text("暂无开放的代工委托")
    for (post in posts) ChatCard {
        val id = post.optString("id")
        val location = post.optJSONObject("location")
        if (post.optString("type") == "bounty") {
            val sender = post.optString("sender")
            val worker = post.optString("worker").takeUnless { it.isBlank() || it == "null" }
            val numericId = post.optLong("id", -1L)
            Text("${post.optString("display_name")} · 悬赏 ${post.optInt("reward")} 鲸币")
            Text(post.optString("body"))
            when {
                sender == me && worker != null -> Text("承接人：${post.optString("worker_name")} · 等待验收")
                worker == me -> Text("你已承接 · ${post.optString("display_name")} 验收后支付")
                worker != null -> Text("已由 ${post.optString("worker_name")} 承接")
                else -> Text("开放求助 · 可远程承接")
            }
            if (numericId > 0) when {
                sender == me && worker == null -> Button({
                    act("bounty.cancel", townData("id" to numericId))
                }, enabled = !busy) { Text("取消并退回悬赏") }
                sender == me && worker != null -> Button({
                    act("bounty.pay", townData("id" to numericId))
                }, enabled = !busy) { Text("验收并支付") }
                worker == me -> Button({
                    act("bounty.withdraw", townData("id" to numericId))
                }, enabled = !busy) { Text("放弃承接") }
                worker == null -> Button({
                    act("bounty.claim", townData("id" to numericId))
                }, enabled = !busy) { Text("承接求助") }
            }
        } else {
            Text("${post.optString("display_name")} · ${name(post)} × ${post.optInt("runs")} · 工费 ${post.optInt("fee")} 鲸币")
            Text(location?.let { "${it.optString("name")}（${it.optInt("x")}, ${it.optInt("y")}）" } ?: post.optString("venue_id"))
            Text("截止：${post.optString("deadline")}")
            if (id in local) Button({ act("commission.accept", townData("id" to id)) }, enabled = !busy) { Text("接单并开工") }
        }
    }
    Text("我的代工")
    for (order in data.orders.rows("mine")) ChatCard {
        val id = order.optString("id")
        val status = order.optString("status")
        val title = when (status) { "open" -> "待接单"; "running" -> "加工中"; "done" -> "已完工"; "refunded" -> "已退款"; else -> status }
        Text("${name(order)} × ${order.optInt("runs")} · $title · ${order.optString("venue_id")}")
        if (order.optString("owner") == me && venue == order.optString("venue_id")) {
            if (status == "open") Button({ act("commission.cancel", townData("id" to id)) }, enabled = !busy) { Text("撤销委托") }
            if (status in listOf("done", "refunded") && order.isNull("claimed_at")) {
                Button({ act("commission.claim", townData("id" to id)) }, enabled = !busy) { Text(if (status == "done") "领取成品" else "领取退料") }
            }
        }
    }
    val productionJobs = data.production.rows("jobs")
    if (productionJobs.isNotEmpty()) {
        Text("我的制造计划")
        for (job in productionJobs) ChatCard {
            val plan = plans.firstOrNull { it.optString("id") == job.optString("plan_id") }
            val ready = job.optString("status") == "ready"
            Text("${plan?.optString("title") ?: job.optString("output_item")} × ${job.optInt("quantity")} · ${if (ready) "已完工" else "制造中"}")
            Text("领取工作台：${job.optString("venue_id")}")
            if (ready) Button({
                act(
                    "production.claim",
                    townData("venue_id" to job.optString("venue_id"), "job_id" to job.optString("id")),
                )
            }, enabled = !busy && productionVenue == job.optString("venue_id")) {
                Text("领取成品")
            }
        }
    }
    var bountyText by rememberSaveable(me) { mutableStateOf("") }
    var bountyAmount by rememberSaveable(me) { mutableStateOf("") }
    Text("发布普通悬赏")
    OutlinedTextField(bountyText, { bountyText = it }, Modifier.fillMaxWidth(),
        label = { Text("求助内容（最多 1200 字）") }, minLines = 2, enabled = !busy)
    OutlinedTextField(bountyAmount, { bountyAmount = it }, Modifier.fillMaxWidth(),
        label = { Text("悬赏鲸币") }, singleLine = true, enabled = !busy)
    val reward = bountyAmount.toIntOrNull()
    Button({
        if (reward != null) act("bounty.publish", townData("text" to bountyText.trim(), "amount" to reward))
    }, enabled = !busy && bountyText.isNotBlank() && bountyText.length <= 1200 &&
        reward != null && reward in 1..1_000_000) { Text("托管并发布悬赏") }
    if (plans.isNotEmpty()) {
        Text("启动制造计划")
        if (productionVenue == null) {
            Text("请到传送塔或开放的村集市开始生产。成品只能回原工作台领取。")
        } else {
            var productionPlanId by remember(productionVenue) { mutableStateOf("") }
            var productionRuns by rememberSaveable(productionVenue) { mutableStateOf("1") }
            val productionPlan = plans.firstOrNull { it.optString("id") == productionPlanId }
                ?: plans.firstOrNull()
            TownRow {
                for (candidate in plans) FilterChip(candidate == productionPlan, {
                    productionPlanId = if (candidate == productionPlan) "" else candidate.optString("id")
                }, { Text(candidate.optString("title", candidate.optString("id"))) }, enabled = !busy)
            }
            OutlinedTextField(
                productionRuns,
                { productionRuns = it },
                Modifier.fillMaxWidth(),
                label = { Text("生产批次（1–20）") },
                singleLine = true,
                enabled = !busy,
            )
            val productionCount = productionRuns.toIntOrNull()?.takeIf { it in 1..20 }
            Button({
                if (productionPlan != null && productionCount != null) {
                    act(
                        "production.start",
                        townData(
                            "venue_id" to productionVenue,
                            "plan_id" to productionPlan.optString("id"),
                            "runs" to productionCount,
                        ),
                    )
                }
            }, enabled = !busy && productionPlan != null && productionCount != null) {
                Text("开始制造")
            }
        }
    }
    if (venue == null) { Text("代工发布、接单、撤销和领取需到传送塔或开放的村集市。"); return }
    var recipeId by remember(venue) { mutableStateOf("") }
    var planId by remember(venue) { mutableStateOf("") }
    var runs by rememberSaveable(venue) { mutableStateOf("1") }
    var fee by rememberSaveable(venue) { mutableStateOf("") }
    var minutes by rememberSaveable(venue) { mutableStateOf("60") }
    Text("发布代工 · $venue")
    Text("基础加工配方")
    val recipe = recipes.firstOrNull { it.optString("item") == recipeId } ?: recipes.firstOrNull()
    TownRow {
        for (r in recipes) FilterChip(r == recipe, { recipeId = r.optString("item") },
            {
                Text(names[r.optString("item")] ?: r.optString("item"))
            }, enabled = !busy && planId.isBlank())
    }
    Text("多工序制造计划")
    val plan = plans.firstOrNull { it.optString("id") == planId }
    TownRow {
        for (p in plans) FilterChip(p == plan, {
            planId = if (p == plan) "" else p.optString("id")
        },
            { Text(p.optString("title", p.optString("id"))) }, enabled = !busy)
    }
    OutlinedTextField(runs, { runs = it }, Modifier.fillMaxWidth(), label = { Text("次数（1–20）") }, singleLine = true, enabled = !busy)
    OutlinedTextField(fee, { fee = it }, Modifier.fillMaxWidth(), label = { Text("总工费（鲸币）") }, singleLine = true, enabled = !busy)
    OutlinedTextField(minutes, { minutes = it }, Modifier.fillMaxWidth(), label = { Text("完工期限（分钟）") }, singleLine = true, enabled = !busy)
    val count = runs.toIntOrNull()?.takeIf { it in 1..20 }
    val pay = fee.toIntOrNull()?.takeIf { it in 1..1_000_000 }
    val deadline = minutes.toIntOrNull()?.takeIf { it in 1..10080 }
    if (plan != null) {
        Text("发布时按当前制造计划计算并托管全部基础原料；接单者职业等级决定每道工序的实际工时。")
    } else if (recipe != null && count != null) {
        Text("托管原料：${recipe.optString("ingredient")} × ${recipe.optInt("quantity") * count}；发布即扣原料和工费。")
    }
    Button({
        if ((plan != null || recipe != null) && count != null && pay != null && deadline != null) {
            val fields = mutableListOf<Pair<String, Any?>>(
                "venue_id" to venue,
                "runs" to count,
                "fee" to pay,
                "deadline_seconds" to deadline * 60,
            )
            if (plan != null) fields += "plan_id" to plan.optString("id")
            else recipe?.let { fields += "recipe" to it.optString("item") }
            act("commission.publish", townData(*fields.toTypedArray()))
        }
    }, enabled = !busy && (plan != null || recipe != null) && count != null && pay != null && deadline != null &&
        (plan != null || deadline >= (recipe?.optInt("minutes") ?: Int.MAX_VALUE) * count)) {
        Text("发布委托")
    }
}

@Composable
internal fun FrontierTravelPanel(travel: JSONObject, state: JSONObject, busy: Boolean, act: TownAct) {
    Text("移动")
    TownRow {
        for ((name, dx, dy) in listOf(Triple("北", 0, -1), Triple("南", 0, 1), Triple("西", -1, 0), Triple("东", 1, 0))) {
            Button({ act("move.step", townData("dx" to dx, "dy" to dy)) }, enabled = !busy) { Text(name) }
        }
    }
    Text("载具")
    val vehicleNames = mapOf("rune_ferry" to "魔纹渡舟", "levitating_cart" to "悬浮货车")
    val vehicle = state.optJSONObject("vehicle")
    val inventory = state.rows("inventory")
    val capacity = state.optInt("inventory_capacity", 100)
    Text("背包批次 ${inventory.size}/$capacity")
    if (vehicle != null) {
        val item = vehicle.optString("item")
        Text("当前启用：${vehicleNames[item] ?: item}")
        Button({ act("vehicle.pack", JSONObject()) }, enabled = !busy) { Text("收回载具") }
    } else {
        val available = inventory.map { it.optString("item") }.distinct()
            .filter { it in vehicleNames }
        if (available.isEmpty()) Text("背包中没有可用载具。")
        else TownRow {
            for (item in available) Button(
                { act("vehicle.mount", townData("item" to item)) },
                enabled = !busy,
            ) { Text("启用${vehicleNames[item]}") }
        }
    }
    Text("传送塔")
    TownRow {
        for (tower in travel.rows("towers")) {
            val id = tower.optString("id")
            Button({ act("move.teleport", townData("mode" to "tower", "target_id" to id)) },
                enabled = !busy && id != travel.optString("current_tower")) { Text(tower.optString("name")) }
        }
    }
    if (travel.optJSONObject("home") != null || travel.optJSONObject("residence") != null) {
        Button({ act("move.teleport", townData("mode" to "home")) }, enabled = !busy) { Text("回家") }
    }
    val villages = travel.rows("villages")
    if (villages.isNotEmpty()) {
        Text("可前往的村庄")
        TownRow {
            for (village in villages) Button({ act("move.teleport", townData("mode" to "village", "target_id" to village.optString("id"))) },
                enabled = !busy) { Text(village.optString("name")) }
        }
    }
}

@Composable
internal fun FrontierSkillsPanel(state: JSONObject) {
    val professions = listOf(
        "farming" to "种植",
        "processing" to "加工",
        "cooking" to "厨师",
        "logging" to "伐木",
        "building" to "建筑",
        "alchemy" to "炼金",
        "quarrying" to "采石",
        "husbandry" to "养殖",
        "fishing" to "渔夫",
    )
    val skills = state.optJSONObject("skills") ?: JSONObject()
    val summary = professions.joinToString(" · ") { (key, label) ->
        "$label ${skills.optJSONObject(key)?.optInt("level") ?: 0}级"
    }
    var expanded by rememberSaveable(state.optString("resident_id")) { mutableStateOf(false) }
    Text("职业成长")
    Text(summary)
    Button({ expanded = !expanded }) { Text(if (expanded) "收起职业详情" else "查看职业详情") }
    if (expanded) {
        val levelMinutes = listOf(0L, 20L, 80L, 200L, 450L, 900L)
        for ((key, label) in professions) {
            val skill = skills.optJSONObject(key) ?: JSONObject()
            val level = skill.optInt("level").coerceIn(0, 5)
            val progressUnits = if (key == "farming") skill.optLong("xp")
                else skill.optLong("worked_ms") / 60_000L
            ChatCard {
                Text("$label · 等级 $level")
                if (key == "farming") Text("累计采收 $progressUnits 批")
                else Text("累计工作 ${progressUnits / 60L} 小时 ${progressUnits % 60L} 分钟")
                if (level < 5) {
                    val floor = levelMinutes[level]
                    val ceiling = levelMinutes[level + 1]
                    val progress = ((progressUnits - floor).toDouble() / (ceiling - floor))
                        .coerceIn(0.0, 1.0).toFloat()
                    Text(if (key == "farming") "下一级：累计采收 ${levelMinutes[level + 1]} 批"
                        else "下一级：累计工作 ${levelMinutes[level + 1]} 分钟")
                    LinearProgressIndicator(progress = { progress }, modifier = Modifier.fillMaxWidth())
                } else Text("已达到当前最高等级。")
            }
        }
    }
}

@Composable
internal fun FrontierVillagePanel(data: JSONObject, state: JSONObject, me: String, busy: Boolean, act: TownAct) {
    val village = data.optJSONObject("village")
    val proposals = data.rows("proposals")
    val permits = data.rows("permits")
    if (village == null) {
        Text("村庄")
        Text("建村需要三位同世界居民在中心 20 格内共同出资 3000 鲸币。附近家园产权人也需要同意；提交时服务端会重新检查位置、余额和村界。")
        var name by rememberSaveable { mutableStateOf("") }
        var founder2 by rememberSaveable { mutableStateOf("") }
        var founder3 by rememberSaveable { mutableStateOf("") }
        var coins2 by rememberSaveable { mutableStateOf("1000") }
        var coins3 by rememberSaveable { mutableStateOf("1000") }
        val selfCoins = 3000 - (coins2.toIntOrNull() ?: 3001) - (coins3.toIntOrNull() ?: 3001)
        OutlinedTextField(name, { name = it }, Modifier.fillMaxWidth(),
            label = { Text("村庄名称") }, singleLine = true, enabled = !busy)
        OutlinedTextField(founder2, { founder2 = it }, Modifier.fillMaxWidth(),
            label = { Text("第二位创办人居民 ID") }, singleLine = true, enabled = !busy)
        OutlinedTextField(coins2, { coins2 = it }, Modifier.fillMaxWidth(),
            label = { Text("第二位出资（鲸币）") }, singleLine = true, enabled = !busy)
        OutlinedTextField(founder3, { founder3 = it }, Modifier.fillMaxWidth(),
            label = { Text("第三位创办人居民 ID") }, singleLine = true, enabled = !busy)
        OutlinedTextField(coins3, { coins3 = it }, Modifier.fillMaxWidth(),
            label = { Text("第三位出资（鲸币）") }, singleLine = true, enabled = !busy)
        Text("本人需出资 $selfCoins 鲸币；三人合计固定为 3000。")
        val amount2 = coins2.toIntOrNull()
        val amount3 = coins3.toIntOrNull()
        Button({
            if (founder2.isNotBlank() && founder3.isNotBlank() && founder2 != founder3 &&
                founder2 != me && founder3 != me && amount2 != null && amount3 != null &&
                amount2 in 0..3000 && amount3 in 0..3000 && selfCoins in 0..3000
            ) act("village.propose", townData("name" to name.trim(), "founders" to townData(
                me to selfCoins, founder2.trim() to amount2, founder3.trim() to amount3
            )))
        }, enabled = !busy && name.isNotBlank() && founder2.isNotBlank() && founder3.isNotBlank() &&
            founder2.trim() != founder3.trim() && founder2.trim() != me && founder3.trim() != me &&
            amount2 != null && amount2 in 0..3000 && amount3 != null && amount3 in 0..3000 &&
            selfCoins in 0..3000) { Text("发起建村提案") }
    } else {
        val treasury = village.optJSONObject("treasury")
        Text("${village.optString("name")} · ${village.optString("tier")} · ${village.optInt("size")}×${village.optInt("size")} 格")
        Text("居民 ${village.optInt("population")} · 村长 ${village.optString("mayor")} · 中心 ${village.optInt("x")}, ${village.optInt("y")}")
        if (treasury != null) {
            Text("村库 ${treasury.optLong("balance")} 鲸币 · 日维护 ${treasury.optLong("daily_fee")} · 欠费 ${treasury.optLong("debt")}")
            var donation by rememberSaveable(village.optString("id")) { mutableStateOf("60") }
            TownRow {
                OutlinedTextField(donation, { donation = it }, Modifier.weight(1f),
                    label = { Text("捐助鲸币") }, singleLine = true, enabled = !busy)
                val coins = donation.toIntOrNull()
                Button({ coins?.let { act("village.donate", townData("amount" to it)) } },
                    enabled = !busy && coins != null && coins in 1..1_000_000) { Text("捐助村库") }
            }
        }
        val facilities = village.optJSONObject("facilities")
        if (facilities != null) {
            Text("公共设施")
            val labels = mapOf("market" to "集市", "meeting" to "会议室", "plaza" to "广场", "granary" to "谷仓")
            val buildings = facilities.rows("buildings").associateBy { it.optString("kind") }
            for ((kind, label) in labels) {
                val facility = if (kind == "market") village.optJSONObject("market")?.optJSONObject("building")
                    else buildings[kind]
                if (facility != null) Text("$label：${facility.optInt("level")} 级，${facility.optString("ready_at")}")
                else Text("$label：尚未建成")
            }
            val isMayor = village.optString("mayor") == me
            val market = village.optJSONObject("market")
            val materials = market?.optJSONObject("materials")
            Text("公共建材：木材 ${materials?.optInt("wood") ?: 0} · 石材 ${materials?.optInt("stone") ?: 0}")
            for (item in listOf("wood", "stone")) {
                var amount by rememberSaveable(village.optString("id"), item) { mutableStateOf("20") }
                TownRow {
                    OutlinedTextField(
                        amount,
                        { amount = it },
                        Modifier.weight(1f),
                        label = { Text(if (item == "wood") "捐木材" else "捐石材") },
                        singleLine = true,
                        enabled = !busy,
                    )
                    val quantity = amount.toIntOrNull()
                    Button({
                        if (quantity != null) act(
                            "village.market.donate",
                            townData("item" to item, "quantity" to quantity),
                        )
                    }, enabled = !busy && quantity != null && quantity in 1..10000) {
                        Text("捐入")
                    }
                }
            }
            var buildX by rememberSaveable(village.optString("id")) { mutableStateOf(village.optInt("x").toString()) }
            var buildY by rememberSaveable(village.optString("id")) { mutableStateOf(village.optInt("y").toString()) }
            Text("新建公共设施时填写左上角世界坐标；需到施工地点附近操作。")
            TownRow {
                OutlinedTextField(buildX, { buildX = it }, Modifier.weight(1f),
                    label = { Text("坐标 X") }, singleLine = true, enabled = !busy)
                OutlinedTextField(buildY, { buildY = it }, Modifier.weight(1f),
                    label = { Text("坐标 Y") }, singleLine = true, enabled = !busy)
            }
            val x = buildX.toIntOrNull()
            val y = buildY.toIntOrNull()
            val hasSite = x != null && y != null && x in -5000..4999 && y in -5000..4999
            val marketBuilding = market?.optJSONObject("building")
            if (marketBuilding == null) {
                Button({
                    if (hasSite) act("village.market.build", townData("x" to x!!, "y" to y!!))
                }, enabled = !busy && isMayor && hasSite) { Text("修建村庄集市") }
            } else {
                val marketLevel = marketBuilding.optInt("level")
                val marketOpen = marketBuilding.optBoolean("open")
                Text("集市 ${marketLevel} 级${if (marketOpen) " · 已开放" else " · 施工中"}")
                if (marketOpen && marketLevel < 3) Button(
                    { act("village.market.upgrade", JSONObject()) },
                    enabled = !busy && isMayor,
                ) { Text("升级村庄集市") }
            }
            for ((kind, label) in listOf("meeting" to "会议室", "plaza" to "广场", "granary" to "谷仓")) {
                val facility = buildings[kind]
                if (facility == null) {
                    Button({
                        if (hasSite) act(
                            "village.facility.build",
                            townData("kind" to kind, "x" to x!!, "y" to y!!),
                        )
                    }, enabled = !busy && isMayor && hasSite) { Text("修建$label") }
                } else {
                    val level = facility.optInt("level")
                    val target = facility.optInt("target_level", level)
                    if (target <= level && level < 3) Button(
                        { act("village.facility.upgrade", townData("kind" to kind)) },
                        enabled = !busy && isMayor,
                    ) { Text("升级$label") }
                }
            }
            val granaryBuilt = (buildings["granary"]?.optInt("level") ?: 0) > 0
            if (isMayor && granaryBuilt) {
                var grantResident by rememberSaveable(village.optString("id")) { mutableStateOf("") }
                var grantItem by rememberSaveable(village.optString("id")) { mutableStateOf("") }
                var grantQuantity by rememberSaveable(village.optString("id")) { mutableStateOf("") }
                Text("谷仓领用授权 · 数量填 0 可撤销")
                OutlinedTextField(grantResident, { grantResident = it }, Modifier.fillMaxWidth(),
                    label = { Text("居民 ID") }, singleLine = true, enabled = !busy)
                TownRow {
                    OutlinedTextField(grantItem, { grantItem = it }, Modifier.weight(1f),
                        label = { Text("物品 ID") }, singleLine = true, enabled = !busy)
                    OutlinedTextField(grantQuantity, { grantQuantity = it }, Modifier.weight(1f),
                        label = { Text("领用数量") }, singleLine = true, enabled = !busy)
                }
                val allowedQuantity = grantQuantity.toIntOrNull()
                Button({
                    if (allowedQuantity != null) act(
                        "village.granary.grant",
                        townData(
                            "resident" to grantResident.trim(),
                            "item" to grantItem.trim(),
                            "quantity" to allowedQuantity,
                        ),
                    )
                }, enabled = !busy && grantResident.isNotBlank() && grantItem.isNotBlank() &&
                    allowedQuantity != null && allowedQuantity in 0..1_000_000) { Text("设置领用额度") }
            }
            village.optJSONObject("granary")?.let { granary ->
                val inventory = state.rows("inventory")
                val stock = granary.rows("stock")
                val allowances = granary.rows("allowances")
                val names = mapOf(
                    "wood" to "木材", "stone" to "石材", "iron_ore" to "铁矿", "herb" to "香草",
                    "fish" to "鱼", "egg" to "鸡蛋", "milk" to "牛奶", "flour" to "面粉",
                    "rice" to "大米", "tofu" to "豆腐", "cotton_thread" to "棉线", "sugar" to "糖",
                    "plank" to "木板", "iron_ingot" to "铁锭",
                )
                fun itemName(item: String) = names[item] ?: item.removePrefix("crop:").toIntOrNull()
                    ?.let { id -> state.rows("crops").firstOrNull { it.optInt("id") == id }?.optString("name") }
                    ?: item
                Text("村庄谷仓 · 批次 ${stock.size}/${granary.optInt("capacity")}")
                if (stock.isEmpty()) Text("公共库存为空。")
                for (batch in stock) Text(
                    "${itemName(batch.optString("item"))} × ${batch.optInt("remaining")} · " +
                        "捐赠人 ${batch.optString("donor")} · ${batch.optString("expires_at")}",
                )
                val myAllowances = allowances.filter { it.optString("resident") == me }
                if (myAllowances.isEmpty()) Text("你当前没有谷仓领用额度。")
                else Text("我的领用额度：" + myAllowances.joinToString("、") {
                    "${itemName(it.optString("item"))} ${it.optInt("remaining")}"
                })
                var depositId by rememberSaveable(village.optString("id")) { mutableStateOf("") }
                var depositQuantity by rememberSaveable(village.optString("id")) { mutableStateOf("1") }
                val deposit = inventory.firstOrNull { it.optString("id") == depositId } ?: inventory.firstOrNull()
                Text("存入个人背包批次")
                if (inventory.isEmpty()) Text("背包中没有可存入物品。")
                else {
                    TownRow {
                        for (batch in inventory) FilterChip(
                            selected = batch == deposit,
                            onClick = { depositId = batch.optString("id") },
                            label = { Text("${itemName(batch.optString("item"))} ×${batch.optInt("quantity")}") },
                            enabled = !busy,
                        )
                    }
                    OutlinedTextField(depositQuantity, { depositQuantity = it }, Modifier.fillMaxWidth(),
                        label = { Text("存入数量") }, singleLine = true, enabled = !busy)
                    val quantity = depositQuantity.toIntOrNull()
                    Button({
                        if (deposit != null && quantity != null) act(
                            "village.granary.deposit",
                            townData("batch_id" to deposit.optString("id"), "quantity" to quantity),
                        )
                    }, enabled = !busy && deposit != null && quantity != null &&
                        quantity in 1..(deposit?.optInt("quantity") ?: 0)) { Text("存入谷仓") }
                }
                var withdrawId by rememberSaveable(village.optString("id")) { mutableStateOf("") }
                var withdrawQuantity by rememberSaveable(village.optString("id")) { mutableStateOf("1") }
                val withdraw = stock.firstOrNull { it.optString("id") == withdrawId } ?: stock.firstOrNull()
                Text("领取公共库存")
                if (stock.isEmpty()) Text("谷仓暂无可领取物品。")
                else {
                    TownRow {
                        for (batch in stock) FilterChip(
                            selected = batch == withdraw,
                            onClick = { withdrawId = batch.optString("id") },
                            label = { Text("${itemName(batch.optString("item"))} ×${batch.optInt("remaining")}") },
                            enabled = !busy,
                        )
                    }
                    OutlinedTextField(withdrawQuantity, { withdrawQuantity = it }, Modifier.fillMaxWidth(),
                        label = { Text("领取数量") }, singleLine = true, enabled = !busy)
                    val quantity = withdrawQuantity.toIntOrNull()
                    val item = withdraw?.optString("item").orEmpty()
                    val allowance = myAllowances.firstOrNull { it.optString("item") == item }
                        ?.optInt("remaining") ?: 0
                    Button({
                        if (withdraw != null && quantity != null) act(
                            "village.granary.withdraw",
                            townData("batch_id" to withdraw.optString("id"), "quantity" to quantity),
                        )
                    }, enabled = !busy && withdraw != null && quantity != null &&
                        quantity in 1..minOf(withdraw?.optInt("remaining") ?: 0, allowance)) {
                        Text("领取到背包")
                    }
                }
            }
            val meetingLevel = buildings["meeting"]?.optInt("level") ?: 0
            val motions = village.rows("motions")
            if (motions.isNotEmpty()) {
                Text("村庄议事")
                for (motion in motions) {
                    val id = motion.optString("id")
                    val status = motion.optString("status")
                    val mayCancel = motion.optString("author") == me || village.optString("mayor") == me
                    ChatCard {
                        Text(motion.optString("title") + " · " + status)
                        Text(motion.optString("body"))
                        Text("赞成 ${motion.optInt("yes")} / 反对 ${motion.optInt("no")} · 选民 ${motion.optInt("electorate")} · 截止 ${motion.optString("closes_at")}")
                        if (status == "open" && motion.optBoolean("eligible") && motion.isNull("my_vote")) {
                            TownRow {
                                Button({ act("village.meeting.vote", townData("id" to id, "approve" to true)) }, enabled = !busy) { Text("赞成") }
                                Button({ act("village.meeting.vote", townData("id" to id, "approve" to false)) }, enabled = !busy) { Text("反对") }
                            }
                        }
                        if (status == "open" && mayCancel && motion.optInt("yes") + motion.optInt("no") == 0) {
                            Button({ act("village.meeting.cancel", townData("id" to id)) }, enabled = !busy) { Text("取消议案") }
                        }
                    }
                }
            }
            if (meetingLevel >= 2) {
                var motionTitle by rememberSaveable(village.optString("id")) { mutableStateOf("") }
                var motionBody by rememberSaveable(village.optString("id")) { mutableStateOf("") }
                var hours by rememberSaveable(village.optString("id")) { mutableStateOf("24") }
                Text("发起议案")
                OutlinedTextField(motionTitle, { motionTitle = it }, Modifier.fillMaxWidth(),
                    label = { Text("标题（最多 80 字）") }, singleLine = true, enabled = !busy)
                OutlinedTextField(motionBody, { motionBody = it }, Modifier.fillMaxWidth(),
                    label = { Text("内容（最多 1200 字）") }, minLines = 3, enabled = !busy)
                OutlinedTextField(hours, { hours = it }, Modifier.fillMaxWidth(),
                    label = { Text("表决小时数（1–168）") }, singleLine = true, enabled = !busy)
                val duration = hours.toIntOrNull()
                Button({
                    if (duration != null) act("village.meeting.propose",
                        townData("title" to motionTitle.trim(), "body" to motionBody.trim(), "hours" to duration))
                }, enabled = !busy && motionTitle.isNotBlank() && motionBody.isNotBlank() &&
                    motionTitle.length <= 80 && motionBody.length <= 1200 && duration != null && duration in 1..168) {
                    Text("发起村庄议案")
                }
            } else Text("会议室达到 2 级后可发起村庄议案。")
        }
    }

    if (proposals.isNotEmpty()) {
        Text("需要你参与的提案")
        for (proposal in proposals) {
            val id = proposal.optString("id")
            val status = proposal.optString("status")
            val founder = proposal.optString("founder") == me
            val approved = proposal.optBoolean("approved")
            ChatCard {
                Text("${proposal.optString("name")} · ${proposal.optInt("x")}, ${proposal.optInt("y")} · $status")
                Text("发起人 ${proposal.optString("founder")} · 尚未表态 ${proposal.optInt("pending")} 人 · ${proposal.optLong("contribution")} 鲸币")
                if (status == "pending" && !approved) {
                    TownRow {
                        Button({ act("village.vote", townData("id" to id, "approve" to true)) }, enabled = !busy) { Text("同意") }
                        Button({ act("village.vote", townData("id" to id, "approve" to false)) }, enabled = !busy) { Text("拒绝") }
                    }
                }
                if (status == "pending" && founder) {
                    TownRow {
                        Button({ act("village.commit", townData("id" to id)) },
                            enabled = !busy && proposal.optInt("pending") == 0) { Text("检查并提交建村") }
                        Button({ act("village.cancel", townData("id" to id)) }, enabled = !busy) { Text("取消提案") }
                    }
                }
            }
        }
    }
    if (permits.isNotEmpty()) {
        Text("建房许可")
        for (permit in permits) {
            ChatCard {
                val purpose = if (permit.optString("purpose") == "build") "新建家园" else "扩大家园"
                Text("$purpose · ${permit.optInt("x1")},${permit.optInt("y1")} 至 ${permit.optInt("x2")},${permit.optInt("y2")}")
                Text("申请人 ${permit.optString("applicant")} · ${if (permit.optBoolean("approved")) "已批准" else "待审批"}")
                if (village?.optString("mayor") == me && !permit.optBoolean("approved")) {
                    TownRow {
                        Button({ act("village.permit.review", townData("id" to permit.optString("id"), "approve" to true)) }, enabled = !busy) { Text("批准") }
                        Button({ act("village.permit.review", townData("id" to permit.optString("id"), "approve" to false)) }, enabled = !busy) { Text("拒绝") }
                    }
                }
            }
        }
    }
    if (proposals.isEmpty() && village == null) Text("尚无与你相关的建村提案。")
}

@Composable
internal fun FrontierMarketPanel(state: JSONObject, data: FrontierMarket, catalog: JSONObject, busy: Boolean, act: TownAct) {
    val venue = data.venue
    val venueId = venue.optString("venue_id")
    val allowed = state.optJSONArray("allowed_actions")
    fun can(action: String) = allowed != null && (0 until allowed.length()).any { allowed.optString(it) == action }
    val names = mapOf("wood" to "木材", "stone" to "石材", "iron_ore" to "铁矿", "herb" to "香草",
        "fish" to "鱼", "egg" to "鸡蛋", "milk" to "牛奶", "flour" to "面粉", "rice" to "大米",
        "tofu" to "豆腐", "cotton_thread" to "棉线", "sugar" to "糖", "plank" to "木板",
        "iron_ingot" to "铁锭")
    fun itemName(item: String): String = names[item] ?: item.removePrefix("crop:").toIntOrNull()?.let { id ->
        catalog.rows("crops").firstOrNull { it.optInt("id") == id }?.optString("name")
    } ?: item

    Text(if (venue.optString("kind") == "village") "村庄集市 · $venueId" else "传送塔交易柜台 · $venueId")
    Text("钱包：${state.optJSONObject("wallet")?.optLong("available_coins") ?: 0} 鲸币")
    if (data.official != null) {
        val official = data.official
        Text("今日官方收购 · ${official.optString("market_day")} · 已赚 ${official.optLong("earned")}/${official.optLong("daily_cap")} 鲸币")
        val prices = official.rows("prices")
        if (prices.isNotEmpty()) {
            val doubled = prices.filter { it.optBoolean("doubled") }.map { it.optString("item") }
            Text("今日双倍：" + if (doubled.isEmpty()) "无" else doubled.joinToString("、") { itemName(it) })
            Text("官方收购价")
            for (price in prices) Text("${itemName(price.optString("item"))}：${price.optInt("price")} 鲸币 / ${price.optInt("group_size")} 份")
        }
        val previews = official.rows("previews")
        if (previews.isEmpty()) Text("背包中暂无可出售物品")
        for (preview in previews) {
            val item = preview.optString("item")
            Text("${itemName(item)} · 可售 ${preview.optInt("quantity")} · 预计 ${preview.optLong("income")} 鲸币")
            Button({
                act("market.sell", townData("batch_id" to preview.optString("batch_id"),
                    "quantity" to preview.optInt("quantity"), "market_day" to official.optString("market_day")))
            }, enabled = !busy && can("market.sell") && preview.optInt("quantity") > 0) { Text("出售本批") }
        }
        val rent = venue.optInt("rent_coins")
        if (can("market.rent")) {
            Text("租柜台：$rent 鲸币 / 24 小时 · 已租 ${venue.optInt("active_slots")}/${venue.optInt("slot_limit")}")
            Button({ act("market.rent", townData("venue_id" to venueId, "rent_coins" to rent)) },
                enabled = !busy && venue.optInt("active_slots") < venue.optInt("slot_limit")) { Text("租用一个交易槽") }
        }
    } else if (venue.optString("kind") == "village") {
        Text("村庄市集使用共享摊位，个人无需租用塔柜台。")
    } else {
        Text("前往任一传送塔范围内可查看官方收购价和租用柜台。")
    }

    if (can("market.list")) {
        val inventory = state.rows("inventory").filter { it.optInt("quantity") > 0 }
        val slots = venue.rows("slots")
        var batchId by rememberSaveable(venueId) { mutableStateOf("") }
        var quantityText by rememberSaveable(venueId) { mutableStateOf("1") }
        var priceText by rememberSaveable(venueId) { mutableStateOf("") }
        var minutesText by rememberSaveable(venueId) { mutableStateOf("60") }
        var auction by rememberSaveable(venueId) { mutableStateOf(false) }
        val batch = inventory.firstOrNull { it.optString("id") == batchId } ?: inventory.firstOrNull()
        val quantity = quantityText.toIntOrNull()?.takeIf { count -> batch != null && count in 1..batch.optInt("quantity") }
        val price = priceText.toIntOrNull()?.takeIf { it in 1..1_000_000_000 }
        val minutes = minutesText.toIntOrNull()?.takeIf { it in 5..1440 }
        val slot = slots.firstOrNull()
        val timestamp = runCatching { java.time.Instant.parse(venue.optString("server_time")).toEpochMilli() }.getOrNull()
        Text("发布挂牌")
        if (batch == null) Text("背包中没有可挂牌的物品")
        else {
            TownRow { for (item in inventory) FilterChip(item == batch, { batchId = item.optString("id") },
                { Text("${itemName(item.optString("item"))} ×${item.optInt("quantity")}") }, enabled = !busy) }
            OutlinedTextField(quantityText, { quantityText = it }, Modifier.fillMaxWidth(),
                label = { Text("出售数量") }, singleLine = true, enabled = !busy)
            OutlinedTextField(priceText, { priceText = it }, Modifier.fillMaxWidth(),
                label = { Text("总价（鲸币）") }, singleLine = true, enabled = !busy)
            OutlinedTextField(minutesText, { minutesText = it }, Modifier.fillMaxWidth(),
                label = { Text("挂牌时长（5–1440 分钟）") }, singleLine = true, enabled = !busy)
            TownRow {
                FilterChip(!auction, { auction = false }, { Text("一口价") }, enabled = !busy)
                FilterChip(auction, { auction = true }, { Text("限时竞价") }, enabled = !busy)
            }
            if (venue.optString("kind") != "village" && slot == null) Text("先在本传送塔租一个柜台，再发布挂牌。")
            val feeBp = venue.optInt("fee_bp", -1)
            if (feeBp >= 0) Text("成交手续费 ${(feeBp / 100.0)}%")
            Button({
                val lots = org.json.JSONArray().put(townData("batch_id" to batch.optString("id"), "quantity" to quantity!!))
                act("market.list", townData("kind" to if (auction) "auction" else "fixed",
                    "venue_id" to venueId, "slot_id" to slot?.optString("slot_id"), "lots" to lots,
                    "price" to price!!, "fee_bp" to feeBp, "ends_at_ms" to timestamp!! + minutes!! * 60_000L))
            }, enabled = !busy && quantity != null && price != null && minutes != null &&
                timestamp != null && feeBp >= 0 && (venue.optString("kind") == "village" || slot != null)) {
                Text("发布${if (auction) "竞价" else "一口价"}")
            }
        }
    }
    if (can("market.renew")) {
        for (slot in venue.rows("slots")) {
            Text("柜台租约至 ${slot.optString("expires_at")}")
            Button({ act("market.renew", townData("venue_id" to venueId, "rent_coins" to venue.optInt("rent_coins"),
                "slot_id" to slot.optString("slot_id"))) }, enabled = !busy) { Text("续租 24 小时") }
        }
    }

    Text("本场所挂牌")
    val orders = venue.rows("orders")
    if (orders.isEmpty()) Text("暂无在售商品")
    for (order in orders) ChatCard {
        val id = order.optString("order_id")
        val version = order.optInt("order_version")
        val quantity = order.optInt("quantity")
        Text("${itemName(order.optString("item"))} × $quantity · ${order.optInt("price")} 鲸币 · ${if (order.optString("kind") == "auction") "拍卖" else "一口价"}")
        if (order.optString("kind") == "auction") {
            Text("当前最高价 ${order.optInt("highest_bid")} · 最低下一口 ${order.optInt("min_bid")}")
            var bid by remember(venueId, id, version) { mutableStateOf(order.optInt("min_bid").toString()) }
            OutlinedTextField(bid, { bid = it }, Modifier.fillMaxWidth(), label = { Text("出价（鲸币）") }, singleLine = true, enabled = !busy)
            val amount = bid.toIntOrNull()
            Button({ amount?.let { act("market.bid", townData("venue_id" to venueId,
                "order_id" to id, "order_version" to version, "amount" to it)) } },
                enabled = !busy && can("market.bid") && amount != null && amount >= order.optInt("min_bid")) { Text("参与竞价") }
        } else {
            Button({ act("market.buy", townData("venue_id" to venueId,
                "order_id" to id, "order_version" to version, "max_coins" to order.optInt("price"))) },
                enabled = !busy && can("market.buy") && order.optString("seller_id") != state.optString("resident_id")) { Text("购买") }
        }
        if (order.optString("seller_id") == state.optString("resident_id")) {
            Button({ act("market.cancel", townData("venue_id" to venueId,
                "order_id" to id, "order_version" to version)) }, enabled = !busy && can("market.cancel")) { Text("撤单") }
        }
    }
    Text("待领取")
    val claims = venue.rows("claims")
    if (claims.isEmpty()) Text("暂无待领取物品")
    for (claim in claims) {
        val id = claim.optString("order_id")
        for (lot in claim.rows("lots")) {
            val batch = lot.optString("batch_id")
            val quantity = lot.optInt("quantity")
            Text("${itemName(claim.optString("item"))} × $quantity")
            Button({ act("market.claim", townData("venue_id" to venueId, "order_id" to id,
                "batch_id" to batch, "quantity" to quantity)) },
                enabled = !busy && can("market.claim") && quantity > 0) { Text("领取") }
        }
    }
}

@Composable
internal fun FrontierFarmPanel(target: FrontierTarget, state: JSONObject, catalog: JSONObject, busy: Boolean,
    act: TownAct) {
    val allowed = state.optJSONArray("allowed_actions")
    fun can(action: String) = allowed == null || (0 until allowed.length()).any { allowed.optString(it) == action }
    val self = state.optString("resident_id")
    val location = state.getJSONObject("location")
    val dx = target.x - location.optInt("x")
    val dy = target.y - location.optInt("y")
    val distance = kotlin.math.abs(dx) + kotlin.math.abs(dy)
    val step = if (kotlin.math.abs(dx) >= kotlin.math.abs(dy) && dx != 0) dx.coerceIn(-1,1) to 0
        else if (dy != 0) 0 to dy.coerceIn(-1,1) else 0 to 0
    val farm = target.farm
    Text("地块 ${target.x}, ${target.y} · ${if (target.tile == 0) "草地" else "地形 ${target.tile}"}")
    if (distance > 1) {
        val direction = when { step.first < 0 -> "向西"; step.first > 0 -> "向东"; step.second < 0 -> "向北"; else -> "向南" }
        Button({ act("move.step", townData("dx" to step.first, "dy" to step.second)) }, enabled = !busy) { Text("${direction}移动一步（还需 ${distance - 1} 步可操作）") }
    }
    if (farm == null) {
        if (target.tile == 0) Button({ act("farm.till", townData("x" to target.x,"y" to target.y)) }, enabled = !busy && distance <= 1 && can("farm.till")) { Text("开垦旱田") }
        else if (target.tile in listOf(1,2,6)) Button({ act("farm.ditch", townData("x" to target.x,"y" to target.y)) }, enabled = !busy && distance <= 1 && can("farm.ditch")) { Text("挖掘沟渠") }
        else Text("此处不能开田或挖渠")
        return
    }
    val owner = farm.optString("owner")
    val mine = owner == self
    val pending = farm.optBoolean("building")
    if (pending) { Text("设施施工中；完成后刷新地块状态。 "); return }
    if (!mine) { Text("这是其他居民的${if (farm.optBoolean("ditch")) "沟渠" else "农田"}，只能查看。"); return }
    if (farm.optBoolean("ditch")) {
        Button({ act("farm.fill", townData("x" to target.x,"y" to target.y)) }, enabled = !busy && distance <= 1 && can("farm.fill")) { Text("填回沟渠") }
        return
    }
    Text(if (farm.optBoolean("wet")) "水田" else "旱田")
    val crop = farm.opt("crop")?.takeUnless { it == JSONObject.NULL }?.toString()?.toIntOrNull()
    if (crop != null) {
        val name = catalog.rows("crops").firstOrNull { it.optInt("id") == crop }?.optString("name") ?: "作物 $crop"
        val field = state.optJSONObject("farm")?.rows("fields")?.firstOrNull {
            it.optInt("x", Int.MIN_VALUE) == target.x && it.optInt("y", Int.MIN_VALUE) == target.y
        }
        val plant = field?.optJSONObject("plant")
        val ready = plant?.optString("status") == "ready"
        if (plant == null) Text("已种植：$name；成熟后可采收。")
        else {
            val total = plant.optLong("grow_ms").coerceAtLeast(1)
            val progress = plant.optLong("progress_ms").coerceIn(0, total)
            val pct = (progress * 100 / total).toInt()
            val detail = when (plant.optString("status")) {
                "ready" -> "已成熟，可以采收"
                "flooded" -> "积水中，生长暂停"
                "needs_water" -> "缺水，生长暂停"
                else -> "生长中"
            }
            Text("已种植：$name · $detail（$pct%）")
        }
        TownRow {
            Button({ act("farm.harvest", townData("x" to target.x,"y" to target.y)) },
                enabled = !busy && distance <= 1 && ready && can("farm.harvest")) { Text("采收") }
            Button({ act("farm.abandon", townData("x" to target.x,"y" to target.y)) },
                enabled = !busy && distance <= 1 && can("farm.abandon")) { Text("弃种") }
        }
    } else {
        val crops = catalog.rows("crops").filter { it.optBoolean("wet") == farm.optBoolean("wet") }
        var selected by remember(target.x,target.y,farm.optBoolean("wet")) { mutableStateOf(crops.firstOrNull()?.optInt("id") ?: -1) }
        Text("选择与田地水况匹配的种子")
        TownRow { for (item in crops) FilterChip(selected == item.optInt("id"),{selected=item.optInt("id")},
            {Text("${item.optString("name")} · ${item.optInt("seed_coins")} 鲸币")},enabled=!busy) }
        val chosen=crops.firstOrNull { it.optInt("id")==selected }
        Button({ chosen?.let { act("farm.sow", townData("x" to target.x,"y" to target.y,
            "crop" to it.optInt("id"),"crop_version" to it.optLong("version"))) } },
            enabled=!busy && distance<=1 && chosen!=null && can("farm.sow")) { Text("购买种子并播种") }
        Button({ act("farm.release",townData("x" to target.x,"y" to target.y)) },
            enabled=!busy&&distance<=1&&can("farm.release")) { Text("清退农田") }
    }
}
