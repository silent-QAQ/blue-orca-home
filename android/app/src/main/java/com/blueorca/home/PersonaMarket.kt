package com.blueorca.home

import android.content.ClipData
import android.content.ClipboardManager
import android.widget.Toast
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch

private val markets = listOf("" to "全部", "main" to "娱乐情感", "func" to "工作功能")
private val sorts = listOf("hot" to "热门", "new" to "最新", "title" to "标题")

@Composable
internal fun PersonaMarket(path: String, manage: () -> Unit) {
    val focus = LocalFocusManager.current
    var input by rememberSaveable { mutableStateOf("") }
    var keyword by rememberSaveable { mutableStateOf("") }
    var market by rememberSaveable { mutableStateOf("") }
    var sort by rememberSaveable { mutableStateOf("hot") }
    var page by rememberSaveable { mutableIntStateOf(1) }
    var selected by rememberSaveable { mutableStateOf<String?>(null) }
    var refresh by remember { mutableIntStateOf(0) }
    val query = PersonaQuery(keyword, market, sort, page)
    val scroll = key(query) { rememberLazyListState() }
    var result by remember(query, refresh) { mutableStateOf<PersonaPage?>(null) }
    var error by remember(query, refresh) { mutableStateOf("") }
    LaunchedEffect(query, refresh) {
        try { result = MarketApi.list(query) }
        catch (e: Exception) { error = chatError(e) }
    }
    fun search() {
        focus.clearFocus()
        page = 1
        keyword = input.trim()
        refresh++
    }
    selected?.let { id ->
        key(id) { PersonaDetail(path, id, { selected = null }, manage) }
        return
    }
    LazyColumn(Modifier.fillMaxSize(), state = scroll, contentPadding = PaddingValues(vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp)) {
        item {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(input, { input = it.take(128) }, Modifier.weight(1f), singleLine = true,
                    label = { Text("搜索人格、作者或标签", maxLines = 1, overflow = TextOverflow.Ellipsis) },
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                    keyboardActions = KeyboardActions(onSearch = { search() }))
                FilledTonalButton(onClick = ::search, contentPadding = PaddingValues(horizontal = 14.dp)) { Text("搜索") }
            }
            Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                for ((id, label) in markets) {
                    FilterChip(selected = market == id, onClick = { market = id; search() }, label = { Text(label) })
                }
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(result?.let { "共 ${it.total} 张" } ?: "人格卡", Modifier.weight(1f),
                    style = MaterialTheme.typography.labelLarge, color = chatMuted)
                for ((id, label) in sorts) {
                    TextButton(onClick = { sort = id; search() }, contentPadding = PaddingValues(horizontal = 8.dp),
                        modifier = Modifier.defaultMinSize(minWidth = 48.dp)) {
                        Text(label, color = if (sort == id) MaterialTheme.colorScheme.primary else chatMuted,
                            fontWeight = if (sort == id) androidx.compose.ui.text.font.FontWeight.Bold else null)
                    }
                }
            }
        }
        val data = result
        when {
            error.isNotEmpty() -> item { MarketError(error) { refresh++ } }
            data == null -> item { LinearProgressIndicator(Modifier.fillMaxWidth()) }
            data.cards.isEmpty() -> item {
                Text("没有找到匹配的人格。", color = chatMuted)
                TextButton(onClick = { input = ""; market = ""; search() }) { Text("查看全部人格") }
            }
            else -> {
                items(data.cards) { card ->
                    ChatCard {
                        Text(card.title, style = MaterialTheme.typography.titleMedium)
                        Text(listOfNotNull(if (card.featured) "精选" else null, card.group, card.author)
                            .filter { it.isNotBlank() }.joinToString(" · "),
                            style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.primary)
                        if (card.description.isNotBlank()) Text(card.description, maxLines = 3, overflow = TextOverflow.Ellipsis)
                        if (card.tags.isNotEmpty()) Text(card.tags.joinToString("  ") { "#$it" },
                            style = MaterialTheme.typography.bodySmall, color = chatMuted, maxLines = 2,
                            overflow = TextOverflow.Ellipsis)
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Text("${card.downloads} 次下载", Modifier.weight(1f), color = chatMuted,
                                style = MaterialTheme.typography.labelMedium)
                            FilledTonalButton(onClick = { focus.clearFocus(); selected = card.id }) { Text("预览与导入") }
                        }
                    }
                }
                if (data.total > MARKET_PAGE_SIZE) item {
                    val pages = (data.total - 1) / MARKET_PAGE_SIZE + 1
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween) {
                        TextButton(enabled = page > 1, onClick = { page-- }) { Text("上一页") }
                        Text("$page / $pages")
                        TextButton(enabled = page < pages, onClick = { page++ }) { Text("下一页") }
                    }
                }
            }
        }
    }
}

@Composable
private fun PersonaDetail(path: String, id: String, back: () -> Unit, manage: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var refresh by remember { mutableIntStateOf(0) }
    var preview by remember { mutableStateOf<PersonaPreview?>(null) }
    var name by rememberSaveable { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf("") }
    var saving by remember { mutableStateOf(false) }
    var saved by rememberSaveable { mutableStateOf(false) }
    BackHandler { if (!saving) back() }
    LaunchedEffect(id, refresh) {
        error = ""
        try { preview = MarketApi.detail(id) }
        catch (e: Exception) { error = chatError(e) }
    }
    Row(verticalAlignment = Alignment.CenterVertically) {
        TextButton(onClick = back, enabled = !saving) { Text("返回列表") }
        Text("人格详情", style = MaterialTheme.typography.titleMedium)
    }
    val card = preview
    if (card == null) {
        if (error.isEmpty()) LinearProgressIndicator(Modifier.fillMaxWidth())
        else MarketError(error) { refresh++ }
        return
    }
    val localName = name ?: card.title
    val problem = remember(card, localName) { card.problem(localName) }
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(bottom = 16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp)) {
        ChatCard {
            Text(card.title, style = MaterialTheme.typography.titleMedium)
            if (saved) {
                Text("已将「$localName」添加到我的人格。")
                Button(onClick = manage) { Text("查看我的人格") }
            } else {
                OutlinedTextField(localName, { name = it }, Modifier.fillMaxWidth(), singleLine = true,
                    enabled = !saving, label = { Text("本地人格名称") })
                Text(problem ?: "导入为新人格，保留同名人格和当前会话。", style = MaterialTheme.typography.bodySmall,
                    color = if (problem == null) chatMuted else MaterialTheme.colorScheme.error)
                if (error.isNotEmpty()) Text(error, color = MaterialTheme.colorScheme.error)
                Button(onClick = {
                    if (saving || saved) return@Button
                    saving = true
                    error = ""
                    scope.launch {
                        try {
                            orcaCall(path, card.create(localName))
                            saved = true
                        } catch (e: Exception) { error = chatError(e) }
                        finally { saving = false }
                    }
                }, enabled = !saving && problem == null) { Text(if (saving) "正在导入…" else "导入到我的人格") }
            }
        }
        ChatCard {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("提示词", Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
                TextButton(onClick = {
                    val clipboard = context.getSystemService(ClipboardManager::class.java)
                    clipboard?.setPrimaryClip(ClipData.newPlainText(card.title, card.prompt))
                    Toast.makeText(context, "已复制完整提示词", Toast.LENGTH_SHORT).show()
                }) { Text("复制全文") }
            }
            ChatPlainText(card.prompt)
        }
    }
}
