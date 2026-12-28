package com.blueorca.home

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Button
import androidx.compose.material3.FilterChip
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.KeyboardType
import org.json.JSONObject

@Composable
internal fun FrontierControlPanel(data: JSONObject, busy: Boolean, act: TownAct) {
    val control = data.optJSONObject("control") ?: return
    val mode = control.optString("mode")
    val canManage = data.optString("actor_kind") == "human"
    val budget = control.optJSONObject("budget")
    val configured = control.optJSONObject("configured_budget") ?: budget
    val resident = data.optString("resident_id")
    val epoch = control.optLong("epoch")
    var daily by remember(resident, epoch) { mutableStateOf(configured?.optLong("daily_limit")?.toString().orEmpty()) }
    var single by remember(resident, epoch) { mutableStateOf(configured?.optLong("single_limit")?.toString().orEmpty()) }
    var reserve by remember(resident, epoch) { mutableStateOf(configured?.optLong("min_balance")?.toString().orEmpty()) }
    fun amount(text: String): Long? = if (text.isEmpty()) 0 else text.toLongOrNull()?.takeIf { it >= 0 }
    val dailyLimit = amount(daily)
    val singleLimit = amount(single)
    val minBalance = amount(reserve)
    val valid = dailyLimit != null && singleLimit != null && minBalance != null && singleLimit <= dailyLimit
    val ready = data.optBoolean("agent_session_ready")
    ChatCard {
        Text("Agent 控制与额度", style = MaterialTheme.typography.titleMedium)
        Text(when (mode) {
            "agent" -> if (control.optBoolean("lease_active", true))
                "上次同步：Agent 正在操作。手动操作前请先接管。"
            else "上次同步：Agent 租约已过期。可接管或重新授权。"
            "paused" -> "已暂停 · 可接管角色或重新授权。"
            else -> "当前由真人操作。"
        })
        val goals = mapOf("auto" to "自主决策", "home" to "建设家园", "farm" to "耕种", "earn" to "赚取鲸币", "rest" to "休息")
        control.nullableString("reason")?.takeIf { it.isNotBlank() }?.let { Text("Agent 决策依据：$it") }
        val suggestion = control.optJSONObject("suggestion")
        if (suggestion != null) {
            val response = when (suggestion.nullableString("decision")) {
                "accepted", "accept" -> "已采纳"
                "declined", "rejected", "reject" -> "未采纳"
                null, "pending" -> "待回应"
                else -> suggestion.optString("decision")
            }
            Text("上次建议：${goals[suggestion.optString("goal")] ?: suggestion.optString("goal")} · $response")
        }
        if (canManage && mode == "agent" && control.optBoolean("lease_active")) {
            Text("你可以旁观并提出建议，由 Agent 决定是否采纳。")
            val goal = TownChoice("建议目标", goals, busy)
            Button({ act("control.suggest", townData("goal" to goal)) }, enabled = !busy && goal.isNotBlank()) {
                Text("提交建议")
            }
        }
        budget?.let {
            Text("上次同步：今日已用 ${it.optLong("used_today")} · 剩余 ${it.optLong("remaining_today")} 鲸币")
            Text("单笔上限 ${it.optLong("single_limit")} · 保留 ${it.optLong("min_balance")} · 可新增承诺 ${it.optLong("available_to_commit")} 鲸币")
            Text("跨日仍冻结 ${it.optLong("carryover_held")} 鲸币，其中 Agent 占 ${it.optLong("agent_carryover_held")}。")
        }
        if (canManage) {
            TownRow {
                Button({ act("control.take", JSONObject()) }, enabled = !busy && mode != "manual") { Text("真人接管") }
                TextButton({ act("control.pause", JSONObject()) }, enabled = !busy && mode == "agent") { Text("暂停 Agent") }
            }
            if (mode == "agent") TownConfirm("撤销控制", "撤销当前 Agent 的操作授权并暂停角色？", !busy) {
                act("control.revoke", JSONObject())
            }
            Text(if (ready) "授权给本账号当前登录的 Agent。留空按 0 处理。" else "请先让 Agent 使用本账号登录，再点击页面顶部的刷新。")
            if (ready) {
                FrontierLimitField("日额度（鲸币）", daily, !busy) { daily = it }
                FrontierLimitField("单笔额度（鲸币）", single, !busy) { single = it }
                FrontierLimitField("最低保留余额（鲸币）", reserve, !busy) { reserve = it }
                if (!valid) Text("请输入非负整数，单笔额度不能超过日额度。", color = MaterialTheme.colorScheme.error)
                Button({
                    act("control.grant", townData("daily_limit" to dailyLimit,
                        "single_limit" to singleLimit, "min_balance" to minBalance))
                }, enabled = valid && !busy) { Text(if (mode == "agent") "更新授权" else "交给 Agent") }
            }
        }
    }
}

@Composable
internal fun FrontierAgentKeys(keys: List<JSONObject>?, fresh: String?, busy: Boolean, dismiss: () -> Unit,
    create: (String, List<String>) -> Unit, revoke: (String) -> Unit) {
    val labels = mapOf("observe" to "观察", "work" to "移动与工作", "market" to "交易与委托",
        "organization" to "村庄与合作社", "housing" to "建房与租赁", "social" to "社交", "creative" to "形象与画布")
    var name by remember { mutableStateOf("") }
    var selected by remember { mutableStateOf(listOf("observe")) }
    Text("Agent 密钥", style = MaterialTheme.typography.titleMedium)
    Text("默认只允许观察。同一居民只能有一个活跃 Agent；登录后到小镇页授权操作并设置额度。")
    if (fresh != null) {
        Text("此密钥只显示一次，请妥善保存。")
        SelectionContainer { Text(fresh) }
        Button(dismiss, enabled = !busy) { Text("已保存，隐藏密钥") }
    } else {
        OutlinedTextField(name, { name = it.take(80) }, Modifier.fillMaxWidth(), enabled = !busy,
            singleLine = true, label = { Text("密钥名称") })
        TownRow {
            for ((scope, label) in labels) FilterChip(scope in selected, {
                selected = if (scope in selected) selected - scope else selected + scope
            }, { Text(label) }, enabled = !busy && scope != "observe")
        }
        Button({ create(name.trim(), selected) }, enabled = !busy && name.isNotBlank()) { Text("生成密钥") }
    }
    if (keys != null && keys.isEmpty()) Text("暂无有效密钥")
    for (key in keys.orEmpty()) androidx.compose.runtime.key(key.optString("id")) {
        val keyName = key.optString("name")
        val scopeNames = key.optJSONArray("scopes")?.let { fields ->
            (0 until fields.length()).joinToString("、") { labels[fields.optString(it)] ?: fields.optString(it) }
        }.orEmpty()
        ChatCard {
            Text("$keyName · ${townTime(key.optLong("created_at"))}")
            Text(scopeNames)
            TownConfirm("撤销密钥", "撤销 $keyName 后无法再用它登录。确认撤销？", !busy && fresh == null) {
                revoke(key.getString("id"))
            }
        }
    }
}

@Composable
private fun FrontierLimitField(label: String, value: String, enabled: Boolean, change: (String) -> Unit) {
    OutlinedTextField(value, change, Modifier.fillMaxWidth(), enabled = enabled,
        singleLine = true, label = { Text(label) }, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number))
}
