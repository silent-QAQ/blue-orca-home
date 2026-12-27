package com.blueorca.home

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import org.json.JSONObject

@Composable
internal fun TownLoginPanel(base: String, update: (String) -> Unit, accountBase: String,
    updateAccount: (String) -> Unit, busy: Boolean,
    submit: (TownAuth, String, String, String, String, (TownAuth) -> Unit) -> Unit) {
    var mode by rememberSaveable { mutableStateOf(TownAuth.Login) }
    var email by rememberSaveable { mutableStateOf("") }
    var pass by remember { mutableStateOf("") }
    var code by remember { mutableStateOf("") }
    var name by rememberSaveable { mutableStateOf("") }
    fun switch(to: TownAuth) { mode = to; pass = ""; code = "" }
    TownRow {
        for (tab in TownAuth.entries.filter { it != TownAuth.Resend }) {
            FilterChip(mode == tab, { switch(tab) }, { Text(tab.title) }, enabled = !busy)
        }
    }
    OutlinedTextField(base, { update(it); code = ""; pass = "" }, Modifier.fillMaxWidth(), enabled = !busy,
        label = { Text("小镇服务地址") }, placeholder = { Text("https://域名:35757") }, singleLine = true,
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri))
    OutlinedTextField(accountBase, { updateAccount(it); code = ""; pass = "" }, Modifier.fillMaxWidth(),
        enabled = !busy, label = { Text("账号服务地址（选填）") },
        supportingText = { Text("分机部署时填写；留空则使用小镇服务地址") }, singleLine = true,
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri))
    OutlinedTextField(email, { email = it; code = "" }, Modifier.fillMaxWidth(), enabled = !busy, label = { Text("邮箱") },
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Email), singleLine = true)
    if (mode == TownAuth.Register) OutlinedTextField(name, { name = it }, Modifier.fillMaxWidth(), enabled = !busy,
        label = { Text("居民显示名") }, singleLine = true)
    val needsCode = mode == TownAuth.Verify || mode == TownAuth.Reset
    val needsPass = mode == TownAuth.Login || mode == TownAuth.Reset || mode == TownAuth.Register
    if (needsCode) OutlinedTextField(code, { code = it }, Modifier.fillMaxWidth(), enabled = !busy,
        label = { Text("邮箱验证码") }, singleLine = true)
    if (needsPass) OutlinedTextField(pass, { pass = it }, Modifier.fillMaxWidth(), enabled = !busy,
        label = { Text(if (mode == TownAuth.Login) "密码" else "新密码（至少 8 位）") },
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
        visualTransformation = PasswordVisualTransformation(), singleLine = true)
    val ready = !busy && email.isNotBlank() && base.isNotBlank()
    Button({ submit(mode, email, pass, name, code, ::switch) }, enabled = ready && (!needsPass || pass.isNotBlank()) &&
        (!needsCode || code.isNotBlank()) && (mode != TownAuth.Register || name.isNotBlank())) {
        Text(if (busy) "处理中…" else if (mode == TownAuth.Forgot) "发送重置验证码" else mode.title)
    }
    if (needsCode) TextButton({ submit(if (mode == TownAuth.Verify) TownAuth.Resend else TownAuth.Forgot,
        email, "", "", "", ::switch) }, enabled = ready) { Text("重发验证码") }
}

@Composable
internal fun TownConfirm(label: String, detail: String, enabled: Boolean, execute: () -> Unit) {
    var open by remember(detail) { mutableStateOf(false) }
    TextButton({ open = true }, enabled = enabled) { Text(label) }
    if (open) AlertDialog(onDismissRequest = { open = false }, title = { Text(label) }, text = { Text(detail) },
        confirmButton = { Button({ open = false; execute() }, enabled = enabled) { Text("确认") } },
        dismissButton = { TextButton({ open = false }) { Text("取消") } })
}

@Composable
internal fun TownSocial(s: TownSnapshot, channel: String, data: TownFeed, busy: Boolean,
    peer: String, board: String, text: String, change: (String) -> Unit, amount: String, setAmount: (String) -> Unit,
    act: TownAct, chat: (String) -> Unit, visitBoard: (String) -> Unit) {
    val me = s.map.self.id
    val members = data.members
    val dm = channel == "dm"
    val help = channel == "help"
    val isBoard = channel == "board"
    val recipient = if (dm) peer else board.ifBlank { me }
    if (channel == "friends") {
        var query by rememberSaveable { mutableStateOf("") }
        OutlinedTextField(query, { query = it }, Modifier.fillMaxWidth(), label = { Text("搜索名字或居民 ID") }, singleLine = true)
        val matches = members.filter { it.name.contains(query.trim(), true) || it.id.contains(query.trim(), true) }
        if (matches.isEmpty()) Text("未找到居民，可输入完整 ID 申请好友。")
        if (query.isNotBlank() && members.none { it.id == query.trim() }) {
            TextButton({ act("relation", townData("other" to query.trim(), "op" to "request")) }, enabled = !busy) { Text("按完整 ID 申请") }
        }
        for (m in matches) key(m.id) {
            fun relation(op: String) = act("relation", townData("other" to m.id, "op" to op))
            HorizontalDivider()
            val state = when (m.status) {
                "incoming" -> "收到申请"; "requested" -> "已申请"; "friend" -> "好友"; "blocked" -> "已拉黑"; else -> "居民"
            }
            Text("${m.name} · $state" + if (m.unread > 0) " · ${m.unread} 条未读" else "")
            Text(m.id, color = chatMuted)
            if (m.bio.isNotBlank()) Text(m.bio)
            TownRow {
                when (m.status) {
                    "incoming" -> {
                        Button({ relation("accept") }, enabled = !busy) { Text("同意") }
                        TextButton({ relation("remove") }, enabled = !busy) { Text("拒绝") }
                    }
                    "requested" -> TextButton({ relation("remove") }, enabled = !busy) { Text("撤回申请") }
                    "friend" -> Button({ chat(m.id) }, enabled = !busy) { Text("私聊") }
                    "blocked" -> TextButton({ relation("unblock") }, enabled = !busy) { Text("解除拉黑") }
                    else -> TextButton({ relation("request") }, enabled = !busy) { Text("加好友") }
                }
                if (m.status != "blocked") {
                    TextButton({ visitBoard(m.id) }, enabled = !busy) { Text("留言") }
                    if (m.status == "friend") TownConfirm("移除", "移除好友 ${m.name} 并结束双方委托？", !busy) { relation("remove") }
                    TownConfirm("拉黑", "拉黑 ${m.name} 并解除好友关系？", !busy) { relation("block") }
                }
            }
        }
        return
    }
    if (dm || isBoard) {
        val choices = members.filter { if (dm) it.status == "friend" else it.status != "blocked" }
        val selected = choices.find { it.id == recipient }
        TownRow {
            if (isBoard) FilterChip(recipient == me, { visitBoard("") }, { Text("我的留言板") }, enabled = !busy)
            for (m in choices) FilterChip(m.id == recipient, { if (dm) chat(m.id) else visitBoard(m.id) },
                { Text(m.name + if (m.unread > 0 && dm) " (${m.unread})" else "") }, enabled = !busy)
        }
        if (dm && selected == null) {
            Text(if (choices.isEmpty()) "请先添加好友。" else "请选择要私聊的好友。")
            return
        }
        Text(if (dm) "与 ${selected?.name} 私聊" else "${if (recipient == me) "我" else selected?.name ?: recipient}的公开留言板")
    }
    val reward = if (amount.isBlank()) 0 else amount.toIntOrNull()
    val limit = s.map.economy.optInt("bounty_cap", 1000000)
    if (help) {
        Text("今日悬赏收入 ${s.map.bountyEarned}/$limit · 发布时托管鲸币")
        OutlinedTextField(amount, setAmount, Modifier.fillMaxWidth(), enabled = !busy, label = { Text("悬赏鲸币（留空为普通求助）") },
            singleLine = true, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number))
        if (reward == null || reward !in 0..limit || reward > s.coins) Text("请检查金额、余额与悬赏上限。")
    }
    OutlinedTextField(text, change, Modifier.fillMaxWidth(), label = { Text(if (help) "求助内容" else "消息") }, maxLines = 5)
    val valid = !busy && text.isNotBlank() && text.codePointCount(0, text.length) <= 1200
    if (help && reward != 0) {
        TownConfirm("发布悬赏", "托管 $reward 鲸币，等待其他居民接取？", valid && reward != null && reward in 1..limit && reward <= s.coins) {
            act("offer", townData("text" to text.trim(), "amount" to reward))
        }
    } else Button({
        val payload = townData("channel" to channel, "text" to text.trim())
        if (dm || isBoard) payload.put("target", recipient)
        act("say", payload)
    }, enabled = valid) { Text(if (help) "发布求助" else "发送") }
    if (data.items.isEmpty()) Text("暂无消息", color = chatMuted)
    if (dm) Text("按时间顺序显示，未读较多时请逐页确认。", color = chatMuted)
    val posts = if (dm) data.items else data.items.asReversed()
    for (m in posts) key(m.getLong("id")) {
        val id = m.getLong("id")
        val mine = m.optString("sender") == me
        HorizontalDivider()
        Text("${m.optString("name")} · ${townTime(m.optLong("at"))}" + if (dm && mine) if (m.optBoolean("seen")) " · 已读" else " · 未读" else "", color = chatMuted)
        Text(m.optString("text"))
        if (help) {
            val value = m.optInt("reward")
            val worker = m.nullableString("worker_name")
            val state = when {
                m.optBoolean("settled") -> "已结算"
                m.optBoolean("closed") -> if (value > 0) "已取消" else "已解决"
                worker != null -> "$worker 已接取"
                value > 0 -> "待接取"
                else -> "待解决"
            }
            Text(if (value > 0) "$value 鲸币 · $state" else state)
            m.helpAction(me)?.let { op ->
                val label = when (op) { "close" -> "标为已解决"; "pay" -> "验收并付款"; "claim" -> "接取悬赏"; "withdraw" -> "放弃悬赏"; else -> "取消并退款" }
                TownConfirm(label, if (op == "pay") "向 $worker 支付 $value 鲸币？" else "确认对求助 #$id 执行「$label」？", !busy) {
                    if (op == "close") act("close", townData("id" to id)) else act("bounty", townData("id" to id, "op" to op))
                }
            }
        }
        if (!mine) TownConfirm("举报", "举报 ${m.optString("name")} 的这条消息？", !busy) { act("report", townData("id" to id)) }
    }
    if (dm) data.unreadThrough(peer)?.let { through ->
        Button({ act("read", townData("other" to peer, "through" to through)) }, enabled = !busy) { Text("本页已读，继续查看") }
    }
}
