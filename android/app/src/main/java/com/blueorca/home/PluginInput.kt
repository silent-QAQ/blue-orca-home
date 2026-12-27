package com.blueorca.home

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import org.json.JSONObject

// Return null while the form is incomplete. The host checks the contract again before execution.
@Composable
internal fun PluginInput(tool: JSONObject, enabled: Boolean): String? {
    if (tool.optString("input_format") != "json") {
        var text by remember { mutableStateOf("") }
        OutlinedTextField(text, { if (it.toByteArray().size <= 16384) text = it }, Modifier.fillMaxWidth(),
            label = { Text("工具输入") }, maxLines = 5, enabled = enabled)
        return text
    }
    val schema = tool.getJSONObject("schema")
    val fields = schema.getJSONObject("properties")
    val required = schema.optJSONArray("required")?.let { a -> List(a.length()) { a.getString(it) } }.orEmpty()
    val values = remember { mutableStateMapOf<String, String>() }
    val args = JSONObject()
    var valid = true
    for (name in fields.keys().asSequence().toList().sorted()) {
        val field = fields.getJSONObject(name)
        val type = field.getString("type")
        val title = field.optString("title").ifBlank { name } + if (name in required) " *" else "（选填）"
        val text = values[name].orEmpty()
        val options = field.optJSONArray("enum")
        val choices = when {
            type == "boolean" -> listOf("true" to "是", "false" to "否")
            options != null -> List(options.length()) { options.getString(it) to options.getString(it) }
            else -> emptyList()
        }
        val value: Any? = when (type) {
            "boolean" -> text.toBooleanStrictOrNull()
            "integer" -> text.toLongOrNull()
            "number" -> text.toDoubleOrNull()?.takeIf { it.isFinite() }
            else -> text
        }
        val omitted = text.isEmpty() && name !in required
        val error = when {
            omitted -> false
            value is String -> value.codePointCount(0, value.length) !in
                field.optInt("minLength", 0)..field.optInt("maxLength", 4096) || (options != null && text.isEmpty())
            value is Number -> value.toDouble() !in field.optDouble("minimum", -9007199254740991.0)..field.optDouble("maximum", 9007199254740991.0)
            else -> value == null
        }
        if (choices.isNotEmpty()) {
            ChatChoice(title, text, listOf("" to if (name in required) "请选择" else "不填写") + choices, enabled) { values[name] = it }
        } else {
            val hint = when (type) { "integer" -> "整数"; "number" -> "数字"; else -> "文本" }
            OutlinedTextField(text, { if (it.length <= 8192) values[name] = it }, Modifier.fillMaxWidth(),
                label = { Text(title) }, placeholder = { Text(hint) }, enabled = enabled,
                isError = error && text.isNotEmpty(), maxLines = 4)
        }
        field.optString("description").takeIf { it.isNotBlank() }?.let { Text(it, style = MaterialTheme.typography.bodySmall) }
        if (error) {
            valid = false
            if (text.isNotEmpty()) Text("请检查类型和取值范围", color = MaterialTheme.colorScheme.error)
        } else if (!omitted) args.put(name, value)
    }
    val encoded = args.toString()
    if (encoded.toByteArray().size > 16384) {
        Text("工具输入不能超过 16 KiB", color = MaterialTheme.colorScheme.error)
        return null
    }
    return encoded.takeIf { valid }
}
