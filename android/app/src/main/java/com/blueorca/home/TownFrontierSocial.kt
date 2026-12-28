package com.blueorca.home

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.Button
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import org.json.JSONObject

@Composable
internal fun FrontierSocialProfile(state: JSONObject, busy: Boolean, act: TownAct) {
    val me = state.optString("resident_id")
    val initialBio = state.optString("bio")
    var bio by remember(me, initialBio) { mutableStateOf(initialBio) }
    Text("社交简介")
    OutlinedTextField(
        bio,
        { bio = it },
        Modifier.fillMaxWidth(),
        enabled = !busy,
        label = { Text("其他居民可见，最多 500 字") },
        minLines = 2,
        maxLines = 5,
    )
    Button({
        act("social.bio", townData("text" to bio.trim()))
    }, enabled = !busy && bio.length <= 500 && bio != initialBio) { Text("保存简介") }
}

@Composable
internal fun FrontierSocialPanel(
    state: JSONObject,
    channel: String,
    data: TownFeed,
    busy: Boolean,
    peer: String,
    board: String,
    text: String,
    change: (String) -> Unit,
    act: TownAct,
    chat: (String) -> Unit,
    visitBoard: (String) -> Unit,
) {
    val me = state.optString("resident_id")
    val friends = data.members.filter { it.status == "friend" }

    if (channel == "friends") {
        var query by rememberSaveable { mutableStateOf("") }
        OutlinedTextField(
            query,
            { query = it },
            Modifier.fillMaxWidth(),
            label = { Text("搜索居民姓名或 ID") },
            singleLine = true,
        )
        val matches = data.members.filter {
            query.isBlank() || it.name.contains(query.trim(), true) || it.id.contains(query.trim(), true)
        }
        if (matches.isEmpty()) Text("没有匹配的居民。")
        for (member in matches) {
            HorizontalDivider()
            val relation = when (member.status) {
                "friend" -> "好友"
                "incoming" -> "收到好友申请"
                "requested" -> "已发送申请"
                "blocked" -> "已屏蔽"
                else -> "居民"
            }
            Text("${member.name} · $relation")
            Text(member.id, color = chatMuted)
            if (member.bio.isNotBlank()) Text(member.bio)
            TownRow {
                when (member.status) {
                    "incoming" -> {
                        Button({
                            act("social.relation", townData("other" to member.id, "op" to "accept"))
                        }, enabled = !busy) { Text("接受") }
                        TextButton({
                            act("social.relation", townData("other" to member.id, "op" to "remove"))
                        }, enabled = !busy) { Text("拒绝") }
                    }
                    "requested" -> TextButton({
                        act("social.relation", townData("other" to member.id, "op" to "remove"))
                    }, enabled = !busy) { Text("撤回申请") }
                    "friend" -> {
                        Button({ chat(member.id) }, enabled = !busy) { Text("私聊") }
                        TextButton({ visitBoard(member.id) }, enabled = !busy) { Text("留言板") }
                        TextButton({
                            act("social.relation", townData("other" to member.id, "op" to "remove"))
                        }, enabled = !busy) { Text("移除") }
                    }
                    "blocked" -> TextButton({
                        act("social.relation", townData("other" to member.id, "op" to "unblock"))
                    }, enabled = !busy) { Text("解除屏蔽") }
                    else -> TextButton({
                        act("social.relation", townData("other" to member.id, "op" to "request"))
                    }, enabled = !busy) { Text("添加好友") }
                }
                if (member.status != "blocked") TownConfirm("屏蔽", "屏蔽 ${member.name} 并解除现有好友关系？", !busy) {
                    act("social.relation", townData("other" to member.id, "op" to "block"))
                }
            }
        }
        return
    }

    val dm = channel == "dm"
    val isBoard = channel == "board"
    val recipient = if (dm) peer else board.ifBlank { me }
    if (dm || isBoard) {
        val choices = if (dm) friends else data.members.filter { it.status != "blocked" }
        TownRow {
            if (isBoard) {
                FilterChip(
                    recipient == me,
                    { visitBoard("") },
                    { Text("我的留言板") },
                    enabled = !busy,
                )
            }
            for (member in choices) {
                FilterChip(
                    recipient == member.id,
                    { if (dm) chat(member.id) else visitBoard(member.id) },
                    { Text(member.name + if (dm && member.unread > 0) " · ${member.unread}" else "") },
                    enabled = !busy,
                )
            }
        }
        if (dm && friends.none { it.id == peer }) {
            Text(if (friends.isEmpty()) "还没有好友，先添加好友后即可私聊。" else "请选择一位好友开始私聊。")
            return
        }
        Text(if (dm) "与 ${friends.firstOrNull { it.id == peer }?.name ?: peer} 私聊"
            else "${if (recipient == me) "我的" else "居民 $recipient 的"}留言板")
    }

    val help = channel == "help"
    OutlinedTextField(
        text,
        change,
        Modifier.fillMaxWidth(),
        label = { Text(if (help) "发布求助或悬赏（最多 1200 字）" else "写一条消息（最多 1200 字）") },
        minLines = 2,
        maxLines = 5,
    )
    val valid = text.isNotBlank() && text.codePointCount(0, text.length) <= 1200
    if (help) {
        Button({
            act("social.say", townData("channel" to "help", "text" to text.trim()))
        }, enabled = !busy && valid) { Text("发布普通求助") }
    } else {
        val payload = townData("channel" to channel, "text" to text.trim())
        if (dm || isBoard) payload.put("target", recipient)
        Button({ act("social.say", payload) }, enabled = !busy && valid) { Text("发送") }
    }

    if (data.items.isEmpty()) Text(if (help) "暂无求助帖。" else "暂无消息。", color = chatMuted)
    val visibleItems = if (help) data.items.filter { it.optInt("reward") == 0 } else data.items
    val posts = if (dm) visibleItems else visibleItems.asReversed()
    for (post in posts) {
        val id = post.optLong("id")
        val mine = post.optString("sender") == me
        HorizontalDivider()
        Text(
            "${post.optString("name")} · ${townTime(post.optLong("at"))}" +
                if (dm && mine) if (post.optBoolean("seen")) " · 已读" else " · 未读" else "",
            color = chatMuted,
        )
        Text(post.optString("text"))
        if (help) {
            val reward = post.optInt("reward")
            val worker = post.optString("worker").takeUnless { it.isBlank() || it == "null" }
            val status = when {
                post.optBoolean("settled") -> "已结算"
                post.optBoolean("closed") -> if (reward > 0) "已取消" else "已解决"
                worker != null -> "已有人承接"
                reward > 0 -> "悬赏 $reward 鲸币 · 等待承接"
                else -> "等待回应"
            }
            Text(status)
            post.helpAction(me)?.let { operation ->
                val (type, args, label) = when (operation) {
                    "close" -> Triple("social.close", townData("id" to id), "标记为已解决")
                    else -> Triple("bounty.$operation", townData("id" to id), when (operation) {
                        "claim" -> "承接悬赏"
                        "withdraw" -> "放弃承接"
                        "pay" -> "验收并支付"
                        else -> "取消悬赏并退款"
                    })
                }
                TextButton({ act(type, args) }, enabled = !busy) { Text(label) }
            }
        }
        if (!mine) TextButton({
            act("social.report", townData("id" to id))
        }, enabled = !busy) { Text("举报") }
    }
    if (dm) data.unreadThrough(peer)?.let { through ->
        Button({
            act("social.read", townData("other" to peer, "through" to through))
        }, enabled = !busy) { Text("将已显示私聊标为已读") }
    }
}
