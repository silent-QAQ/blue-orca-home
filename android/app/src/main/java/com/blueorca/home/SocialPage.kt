package com.blueorca.home

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Bitmap
import android.net.Uri
import android.webkit.ValueCallback
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import android.webkit.WebChromeClient
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import java.net.URI

internal fun townOrigin(raw: String): String? = runCatching {
    val uri = URI(raw.trim())
    require(uri.scheme.equals("https", true) && uri.host != null && uri.rawUserInfo == null)
    require(uri.rawPath.isNullOrEmpty() || uri.rawPath == "/")
    require(uri.rawQuery == null && uri.rawFragment == null && !uri.rawAuthority.endsWith(":"))
    require(uri.port == -1 || uri.port in 1..65535)
    val port = if (uri.port in listOf(-1, 443)) "" else ":${uri.port}"
    "https://${uri.host.lowercase()}$port"
}.getOrNull()

@SuppressLint("SetJavaScriptEnabled")
@Composable
internal fun SocialPage(openChatMemory: () -> Unit) {
    val context = LocalContext.current
    val prefs = remember(context) { context.getSharedPreferences("town_session", Context.MODE_PRIVATE) }
    var origin by rememberSaveable { mutableStateOf(townOrigin(prefs.getString("web_origin", "").orEmpty())) }
    var address by rememberSaveable { mutableStateOf(origin ?: prefs.getString("base", "").orEmpty()) }
    var editing by rememberSaveable { mutableStateOf(origin == null) }
    val runner = remember(origin) { TownRunner() }
    val runnerScope = rememberCoroutineScope()
    DisposableEffect(runner) { onDispose { runner.stop() } }
    var headless by rememberSaveable { mutableStateOf(false) }
    var page by remember { mutableStateOf<WebView?>(null) }
    var loading by remember { mutableStateOf(false) }
    var failure by remember { mutableStateOf(false) }
    var pending by remember { mutableStateOf<ValueCallback<Array<Uri>>?>(null) }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.GetContent()) { uri ->
        val callback = pending
        pending = null
        callback?.onReceiveValue(uri?.takeIf { it.scheme == "content" }?.let { arrayOf(it) })
    }
    BackHandler(enabled = editing && origin != null) { editing = false }
    Column(Modifier.fillMaxSize().padding(horizontal = 8.dp)) {
        Row {
            TextButton(onClick = { headless = false }) { Text(if (runner.job != null) "小镇网页 · Agent 运行中" else "小镇网页") }
            TextButton(onClick = { headless = true }, enabled = origin != null) { Text("内置 Agent") }
        }
        if (headless && origin != null) {
            key(origin) { TownHeadlessPane(requireNotNull(origin), runner, runnerScope, openChatMemory) }
            return@Column
        }
        if (editing) {
            Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text("鲸鲸小镇", style = MaterialTheme.typography.titleLarge)
                Text("请填写可信的游戏服务器地址。首次进入需在网页中登录，切换服务器会关闭当前页面。")
                val target = townOrigin(address)
                OutlinedTextField(value = address, onValueChange = { address = it }, singleLine = true,
                    label = { Text("小镇网址") }, placeholder = { Text("https://域名:35757") },
                    isError = address.isNotBlank() && target == null,
                    supportingText = { Text("仅支持 HTTPS 域名或 IP，可附端口，不含路径和参数") },
                    modifier = Modifier.fillMaxWidth())
                Row {
                    Button(enabled = target != null, onClick = {
                        if (target != null) {
                            prefs.edit().putString("web_origin", target).apply()
                            origin = target
                            editing = false
                        }
                    }) { Text("进入小镇") }
                    if (origin != null) TextButton(onClick = { editing = false }) { Text("取消") }
                }
            }
        }
        val base = origin
        if (base != null) key(base) {
            if (!editing) Row(Modifier.fillMaxWidth()) {
                Text(base, Modifier.weight(1f).padding(12.dp), maxLines = 1)
                TextButton(onClick = { address = base; editing = true }) { Text("更换地址") }
            }
            if (loading) LinearProgressIndicator(Modifier.fillMaxWidth())
            if (failure) TextButton(onClick = { page?.loadUrl("$base/") }) {
                Text("小镇加载失败，检查网络或地址后点此重试")
            }
            AndroidView(modifier = Modifier.fillMaxWidth().weight(1f), factory = { ctx ->
                WebView(ctx).apply {
                    page = this
                    settings.apply {
                        javaScriptEnabled = true
                        domStorageEnabled = true
                        setSupportZoom(true)
                        builtInZoomControls = true
                        displayZoomControls = false
                        allowFileAccess = false
                        allowContentAccess = false
                        mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
                    }
                    // Use system confirmation dialogs for sowing, irrigation and queue changes.
                    webChromeClient = object : WebChromeClient() {
                        override fun onShowFileChooser(view: WebView, callback: ValueCallback<Array<Uri>>,
                            params: WebChromeClient.FileChooserParams): Boolean {
                            if (pending != null || "image/png" !in params.acceptTypes) return false
                            pending = callback
                            try {
                                picker.launch("image/png")
                            } catch (_: android.content.ActivityNotFoundException) {
                                pending = null
                                callback.onReceiveValue(null)
                            }
                            return true
                        }
                    }
                    webViewClient = object : WebViewClient() {
                        override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
                            val url = request.url.buildUpon().path("/").clearQuery().fragment(null).build()
                            return townOrigin(url.toString()) != base
                        }
                        override fun onPageStarted(view: WebView, url: String, icon: Bitmap?) {
                            loading = true
                            failure = false
                        }
                        override fun onPageFinished(view: WebView, url: String) { loading = false }
                        override fun onReceivedError(view: WebView, request: WebResourceRequest, error: WebResourceError) {
                            if (request.isForMainFrame) { failure = true; loading = false }
                        }
                        override fun onReceivedHttpError(view: WebView, request: WebResourceRequest, response: WebResourceResponse) {
                            if (request.isForMainFrame) { failure = true; loading = false }
                        }
                    }
                    loadUrl("$base/")
                }
            }, onRelease = { view ->
                if (page === view) page = null
                pending?.onReceiveValue(null)
                pending = null
                view.stopLoading()
                view.webChromeClient = null
                view.webViewClient = WebViewClient()
                view.destroy()
            })
        }
    }
}
