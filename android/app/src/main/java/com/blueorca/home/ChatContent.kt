package com.blueorca.home

import android.content.ClipData
import android.content.ClipboardManager
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em

// A display grammar only. MediaPreview still asks the core to validate the actual file.
private const val TOKEN = "[A-Za-z0-9_-]{1,80}"
private const val IMAGE_ID = "media/(?:uploads/$TOKEN|imagegen/images)/$TOKEN\\.(?:png|jpe?g|webp|gif)"
private const val AUDIO_ID = "media/tts/voice/$TOKEN\\.(?:wav|mp3|ogg)"
internal val replyVoiceMarker = Regex("""\[\[voice:($AUDIO_ID)]]\s*$""")
internal fun replyPlainText(text: String) = text.replace(replyVoiceMarker, "")
    .replace(Regex("""\[\[img:($IMAGE_ID)]]|!\[[^\[\]\n]{0,120}]\(($IMAGE_ID)\)"""), "").trim()
private val inlineToken = Regex(
    """`([^`\n]+)`|\[\[img:($IMAGE_ID)]]|\[\[voice:($AUDIO_ID)]]|!\[[^\[\]\n]{0,120}]\(($IMAGE_ID)\)""" +
        """|\*\*([^*`\[\n]+)\*\*|\*([^*`\[\n]+)\*|~~([^~`\[\n]+)~~"""
)
private val heading = Regex("""^(#{1,6})[ \t]+""")
private val bullet = Regex("""^[-+*][ \t]+""")
private val fence = Regex("""(?m)^ {0,3}```([^`\r\n]*)(?:\r?\n|\z)""")
private val closeFence = Regex("""(?m)^ {0,3}```[ \t]*(?:\r?\n|\z)""")
private val languageName = Regex("""[A-Za-z0-9_+#.-]{1,24}""")

private sealed interface ChatBlock {
    data class Body(val text: AnnotatedString) : ChatBlock
    data class Code(val language: String, val text: String) : ChatBlock
    data class Media(val ids: List<String>) : ChatBlock
    data class Plain(val text: String) : ChatBlock
}

private fun messageBlocks(source: String): List<ChatBlock> {
    // Bound rich layout work for pasted logs, streams and heavily marked-up input.
    if (source.length > 64 * 1024) return listOf(ChatBlock.Plain(source))
    val blocks = mutableListOf<ChatBlock>()
    var body = AnnotatedString.Builder()
    var mediaCount = 0
    var spanCount = 0
    fun flush() {
        val value = body.toAnnotatedString()
        if (value.isNotBlank()) blocks += ChatBlock.Body(value)
        body = AnnotatedString.Builder()
    }
    fun media(id: String) {
        flush()
        val previous = blocks.lastOrNull()
        if (previous is ChatBlock.Media) blocks[blocks.lastIndex] = ChatBlock.Media(previous.ids + id)
        else blocks += ChatBlock.Media(listOf(id))
        mediaCount++
    }
    fun line(raw: String) {
        if (body.length > 0) body.append('\n')
        val title = heading.find(raw)
        val style = when {
            title != null -> SpanStyle(fontWeight = FontWeight.Bold,
                fontSize = when (title.groupValues[1].length) { 1 -> 1.35.em; 2 -> 1.2.em; else -> 1.1.em })
            raw.startsWith("> ") -> SpanStyle(fontStyle = FontStyle.Italic)
            else -> null
        }
        val value = when {
            title != null -> raw.substring(title.range.last + 1)
            raw.startsWith("> ") -> "│ " + raw.substring(2)
            else -> bullet.replaceFirst(raw, "• ")
        }
        var start = body.length
        var offset = 0
        fun finishStyle() {
            if (style != null && body.length > start) body.addStyle(style, start, body.length)
        }
        for (match in inlineToken.findAll(value)) {
            if (++spanCount > 512) break
            body.append(value.substring(offset, match.range.first))
            val groups = match.groupValues
            val id = groups[2].ifEmpty { groups[3] }.ifEmpty { groups[4] }
            if (id.isNotEmpty()) {
                if (mediaCount < 16) {
                    finishStyle()
                    media(id)
                    start = 0
                } else body.append(match.value)
            } else {
                val index = body.length
                val emphasis = when {
                    groups[1].isNotEmpty() -> SpanStyle(fontFamily = FontFamily.Monospace)
                    groups[5].isNotEmpty() -> SpanStyle(fontWeight = FontWeight.Bold)
                    groups[6].isNotEmpty() -> SpanStyle(fontStyle = FontStyle.Italic)
                    else -> SpanStyle(textDecoration = TextDecoration.LineThrough)
                }
                body.append(groups.drop(1).first { it.isNotEmpty() })
                body.addStyle(emphasis, index, body.length)
            }
            offset = match.range.last + 1
        }
        body.append(value.substring(offset))
        finishStyle()
    }
    var offset = 0
    var lines = 0
    while (offset < source.length) {
        val open = fence.find(source, offset)
        val end = open?.range?.first ?: source.length
        if (end > offset) {
            for (raw in source.substring(offset, end).removeSuffix("\n").lineSequence()) {
                if (++lines > 384) return listOf(ChatBlock.Plain(source))
                line(raw)
            }
        }
        flush()
        if (open == null) break
        val start = open.range.last + 1
        val close = closeFence.find(source, start)
        val code = source.substring(start, close?.range?.first ?: source.length)
        val language = open.groupValues[1].trim().takeIf { languageName.matches(it) }.orEmpty()
        blocks += ChatBlock.Code(language, code)
        if (blocks.size > 80) return listOf(ChatBlock.Plain(source))
        offset = close?.let { it.range.last + 1 } ?: source.length
    }
    return blocks
}

@Composable
internal fun ChatContent(path: String, text: String) {
    val blocks = remember(text) { messageBlocks(text) }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        for (block in blocks) when (block) {
            is ChatBlock.Body -> SelectionContainer { Text(block.text, style = MaterialTheme.typography.bodyLarge) }
            is ChatBlock.Plain -> ChatPlainText(block.text)
            is ChatBlock.Code -> CodePanel(block)
            is ChatBlock.Media -> if (block.ids.size == 1) MediaPreview(path, block.ids.first())
                else LazyRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    items(block.ids) { id -> Box(Modifier.width(180.dp)) { MediaPreview(path, id) } }
                }
        }
    }
}

@Composable
private fun CodePanel(block: ChatBlock.Code) {
    val context = LocalContext.current
    var copyLabel by remember(block.text) { mutableStateOf("复制代码") }
    Surface(color = MaterialTheme.colorScheme.surfaceVariant, shape = RoundedCornerShape(12.dp)) {
        Column(Modifier.fillMaxWidth().padding(horizontal = 10.dp, vertical = 4.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(block.language.ifBlank { "代码" }, Modifier.weight(1f), style = MaterialTheme.typography.labelMedium)
                TextButton(enabled = block.text.isNotEmpty(), onClick = {
                    copyLabel = try {
                        val clipboard = checkNotNull(context.getSystemService(ClipboardManager::class.java))
                        clipboard.setPrimaryClip(ClipData.newPlainText("代码", block.text))
                        "已复制"
                    } catch (_: Exception) { "复制失败，重试" }
                }) { Text(copyLabel) }
            }
            ChatPlainText(block.text, code = true)
        }
    }
}

// Page long verbatim content so a single LazyColumn item never lays out an entire log.
@Composable
internal fun ChatPlainText(text: String, muted: Boolean = false, code: Boolean = false) {
    val pages = remember(text) {
        buildList<Int> {
            add(0)
            var lines = 0
            for (i in text.indices) {
                if (text[i] == '\n') lines++
                if ((lines >= 160 || i + 1 - last() >= 4096) && !text[i].isHighSurrogate() && i < text.lastIndex) {
                    add(i + 1)
                    lines = 0
                }
            }
        }
    }
    var page by remember { mutableIntStateOf(0) }
    val current = page.coerceAtMost(pages.lastIndex)
    val value = text.substring(pages[current], pages.getOrNull(current + 1) ?: text.length)
    SelectionContainer {
        Text(value, modifier = if (code) Modifier.horizontalScroll(rememberScrollState()) else Modifier,
            color = if (muted) chatMuted else LocalContentColor.current,
            style = if (muted || code) MaterialTheme.typography.bodySmall else MaterialTheme.typography.bodyLarge,
            fontFamily = if (code) FontFamily.Monospace else null)
    }
    if (pages.size > 1) Row(verticalAlignment = Alignment.CenterVertically) {
        TextButton(enabled = current > 0, onClick = { page = current - 1 }) { Text("上页") }
        Text("${current + 1} / ${pages.size}", style = MaterialTheme.typography.labelMedium)
        TextButton(enabled = current < pages.lastIndex, onClick = { page = current + 1 }) { Text("下页") }
    }
}
