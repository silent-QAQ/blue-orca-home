package com.blueorca.home

import android.annotation.SuppressLint
import android.os.Bundle
import android.webkit.WebChromeClient
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView

class MediaLoginActivity : ComponentActivity() {
    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val url = intent.getStringExtra("url")?.takeIf { it.startsWith("https://") } ?: run { finish(); return }
        val title = intent.getStringExtra("title") ?: "网站登录"
        setContent {
            MaterialTheme(colorScheme = palette) {
                var web by remember { mutableStateOf<WebView?>(null) }
                BackHandler { if (web?.canGoBack() == true) web?.goBack() else finish() }
                Column(Modifier.fillMaxSize().safeDrawingPadding()) {
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                        Text(title, Modifier.padding(16.dp), style = MaterialTheme.typography.titleMedium)
                        TextButton(onClick = ::finish) { Text("完成") }
                    }
                    AndroidView(modifier = Modifier.weight(1f).fillMaxWidth(), factory = { ctx ->
                        WebView(ctx).apply {
                            settings.javaScriptEnabled = true
                            settings.domStorageEnabled = true
                            settings.javaScriptCanOpenWindowsAutomatically = false
                            webViewClient = WebViewClient()
                            webChromeClient = WebChromeClient()
                            loadUrl(url)
                            web = this
                        }
                    }, update = { web = it })
                }
            }
        }
    }
    override fun onDestroy() {
        (window.decorView.rootView as? android.view.ViewGroup)?.let { root ->
            fun dispose(v: android.view.View) { if (v is WebView) { v.stopLoading(); v.destroy() } else if (v is android.view.ViewGroup) for (i in 0 until v.childCount) dispose(v.getChildAt(i)) }
            dispose(root)
        }
        super.onDestroy()
    }
}
