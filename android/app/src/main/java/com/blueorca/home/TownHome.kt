package com.blueorca.home

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import org.json.JSONArray
import org.json.JSONObject

private val floors = mapOf(0 to "地面", 1 to "一楼", 2 to "二楼", -1 to "地下", 3 to "外观")

@Composable
private fun TownGrid(plan: TownBlueprint, selected: Int = -1, onPick: ((Int) -> Unit)? = null) {
    val n = plan.side
    val pick by rememberUpdatedState(onPick)
    val input = if (onPick == null) Modifier else Modifier.pointerInput(n) {
        detectTapGestures { tap ->
            val x = (tap.x * n / size.width).toInt()
            val y = (tap.y * n / size.height).toInt()
            if (x in 0 until n && y in 0 until n) pick?.invoke(x + y * n)
        }
    }
    Canvas(Modifier.fillMaxWidth().aspectRatio(1f).then(input).semantics { contentDescription = "${n}×${n} 家园蓝图" }) {
        val step = size.width / n
        drawRect(Color(0xff707b80))
        plan.cells.forEachIndexed { i, ink ->
            val start = Offset(i % n * step, i / n * step)
            drawRect(Color(inks[ink]), start, Size(step - 1, step - 1))
            if (i == selected) {
                drawRect(Color.Black, start, Size(step, step), style = Stroke(5f))
                drawRect(Color.White, start, Size(step, step), style = Stroke(2f))
            }
        }
    }
}

@Composable
private fun PaintPanel(keyName: String, plan: TownBlueprint, drafts: MutableMap<String, TownDraft>,
    busy: Boolean, publish: String, save: (TownBlueprint) -> Unit) {
    val draft = drafts[keyName] ?: TownDraft(plan)
    val stale = draft.source != plan
    val n = plan.side
    var ink by remember(keyName) { mutableIntStateOf(3) }
    var selected by remember(keyName) { mutableIntStateOf(-1) }
    Text("${floors[plan.layer]} · $n×$n · 版本 ${plan.revision}" + if (draft.current != draft.source) " · 未保存" else "")
    if (stale) Text("该层已有新版本，当前仍显示本机草稿。放弃草稿后可载入新版本。", color = MaterialTheme.colorScheme.error)
    Text(if (ink == 0) "擦除 · 点格恢复底色" else "颜色 $ink · 点格绘制，可一次保存多处", color = chatMuted)
    for (row in 0..1) Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
        for (i in row * 8 until row * 8 + 8) Box(Modifier.weight(1f).height(36.dp).background(Color(inks[i]))
            .border(if (ink == i) 3.dp else 1.dp, if (ink == i) MaterialTheme.colorScheme.primary else Color.Gray)
            .semantics { contentDescription = if (i == 0) "擦除" else "颜色 $i" }
            .clickable(enabled = !busy) { ink = i })
    }
    TownGrid(draft.current, selected) { i ->
        if (!busy) {
            selected = i
            if (!stale) drafts[keyName] = draft.paint(i, ink)
        }
    }
    if (selected >= 0) {
        val point = GridPoint(selected % n, selected / n)
        Text("已选 ${point.key} · 色号 ${draft.current.cells[selected]}")
    }
    TownRow {
        Button({ save(draft.current) }, enabled = !busy && !stale && draft.current != draft.source) { Text(publish) }
        TextButton({ drafts[keyName] = draft.undo() }, enabled = !busy && draft.edits.isNotEmpty()) { Text("撤销") }
        TownConfirm("放弃草稿", "重新载入版本 ${plan.revision}，未保存的笔画会丢失。", !busy && keyName in drafts) { drafts.remove(keyName) }
    }
}

@Composable
internal fun TownHomePanel(s: TownSnapshot, blueprint: TownBlueprint?, layer: Int, busy: Boolean,
    drafts: MutableMap<String, TownDraft>, act: TownAct, switch: (Int) -> Unit) {
    Text("我的家园像素画布", style = MaterialTheme.typography.titleMedium)
    Text("选择楼层绘制作品；编辑和保存不会移动角色，也没有室内交互。", color = chatMuted)
    TownRow {
        for ((floor, title) in floors) FilterChip(floor == layer, { switch(floor) }, { Text(title) }, enabled = !busy)
    }
    val plan = blueprint ?: return
    val key = "home:$layer"
    PaintPanel(key, plan, drafts, busy, "保存画布") { act("design", it.payload()) }
    if (plan.revision > 0) TownConfirm("恢复上一版", "将版本 ${plan.revision - 1} 保存为新版本。",
        !busy && drafts[key] == null) {
        act("restore", townData("layer" to layer, "revision" to plan.revision, "source" to plan.revision - 1))
    }
}

@Composable
internal fun TownCoop(s: TownSnapshot, data: JSONObject, busy: Boolean, drafts: MutableMap<String, TownDraft>, act: TownAct) {
    if (s.map.room != null) { Text("请先在小镇出门，再处理委托。"); return }
    val friends = data.rows("friends")
    val jobs = data.rows("items")
    fun send(op: String, other: String, vararg args: Pair<String, Any?>) =
        act("cooperate", townData("task" to townData("op" to op, "other" to other, *args)))
    if (friends.isEmpty()) Text("添加好友后可委托代收或设计家园。")
    else {
        val who = TownChoice("委托好友", friends.associate { it.getString("id") to it.getString("name") }, busy)
        val scope = TownChoice("委托内容", mapOf("farm" to "仅代收，收成归我") + floors.mapKeys { it.key.toString() }.mapValues { "设计${it.value}" }, busy)
        val minutes = TownChoice("有效期", mapOf("60" to "1 小时", "1440" to "1 天", "10080" to "7 天"), busy)
        TownConfirm("授予委托", "授权 ${friends.find { it.optString("id") == who }?.optString("name")}，有效期 $minutes 分钟。设计稿验收后才生效。", !busy) {
            send("grant", who, "minutes" to minutes.toInt(), "layer" to scope.toIntOrNull())
        }
    }
    if (jobs.isEmpty()) Text("暂无有效委托")
    for (job in jobs) key(job.getLong("id")) {
        val id = job.getLong("id")
        val owner = job.getString("owner") == s.map.self.id
        val other = job.getString(if (owner) "helper" else "owner")
        val layer = if (job.isNull("layer")) null else job.getInt("layer")
        fun update(op: String, vararg args: Pair<String, Any?>) = send(op, other, "id" to id, *args)
        HorizontalDivider()
        Text((if (owner) "委托给 ${job.optString("helper_name")}" else "${job.optString("owner_name")} 委托给我") +
            " · ${floors[layer] ?: "代收"} · ${townTime(job.getLong("expires"))} 到期")
        TownConfirm(if (owner) "撤销" else "退回", "结束委托 #$id？", !busy) { update(if (owner) "revoke" else "decline") }
        if (layer == null) {
            Text("地皮 ${job.optInt("ox")},${job.optInt("oy")} · 已代收 ${job.optInt("collected")} 批")
            val fields = job.optJSONObject("fields") ?: JSONObject()
            if (!owner) for (coord in fields.keys()) {
                val plant = fields.optJSONObject(coord)?.optJSONObject("plant") ?: continue
                val point = GridPoint(coord.substringBefore(',').toInt(), coord.substringAfter(',').toInt())
                val ready = plant.getLong("ready")
                val nearby = s.map.self.position.near(point)
                Button({ update("collect", "x" to point.x, "y" to point.y, "ready" to ready) },
                    enabled = !busy && nearby && s.map.now >= ready) {
                    Text("代收 ${s.map.crops[plant.optInt("crop")]?.name} · $coord" + when {
                        !nearby -> " · 请走近"; ready > s.map.now -> " · 未成熟"; else -> ""
                    })
                }
            }
        } else {
            val original = TownBlueprint(layer, job.optInt("revision"), job.colors("original").ifEmpty { List(if (layer == 3) 256 else 1024) { 0 } })
            if (!owner && job.optString("state") == "open") {
                PaintPanel("job:$id", original, drafts, busy, "提交设计稿") { update("submit", "cells" to JSONArray(it.cells)) }
            } else if (!job.isNull("proposal")) {
                var preview by remember { mutableStateOf(true) }
                TownGrid(if (preview) original.copy(cells = job.colors("proposal")) else original)
                TextButton({ preview = !preview }) { Text(if (preview) "查看原版" else "查看设计稿") }
                if (owner) TownConfirm("验收并发布", "将设计稿发布到${floors[layer]}？", !busy && preview) { update("approve") }
                else Text("已提交，等待屋主验收。")
            } else Text("等待好友提交设计稿。")
        }
    }
}
