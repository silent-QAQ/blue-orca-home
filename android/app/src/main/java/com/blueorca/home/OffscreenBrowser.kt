package com.blueorca.home

import android.app.Application
import android.app.Service
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.net.Uri
import android.os.*
import android.webkit.*
import androidx.webkit.ProxyConfig
import androidx.webkit.ProxyController
import androidx.webkit.WebViewFeature
import org.json.JSONObject

private const val FAILED = """{"error":"failed"}"""
private const val UNSUPPORTED = """{"error":"unsupported"}"""

private val videoPath = Regex("/video/(BV[a-zA-Z0-9]+|av[0-9]+)/?")

private fun videoDesktopUrl(url: String): String? {
    val uri = Uri.parse(url)
    if (uri.scheme != "https" || uri.host !in setOf("www.bilibili.com", "bilibili.com", "m.bilibili.com") ||
        uri.userInfo != null || uri.port !in listOf(-1, 443) ||
        !videoPath.matches(uri.encodedPath.orEmpty())) return null
    return uri.buildUpon().encodedAuthority("www.bilibili.com").build().toString()
}

private fun videoDesktopUserAgent(userAgent: String): String? {
    val chrome = Regex("""\bChrome/[0-9.]+\b""").find(userAgent)?.value ?: return null
    return "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) $chrome Safari/537.36"
}

// UniFFI callbacks run on the Rust worker. Never wait there for the UI thread.
internal object OffscreenBrowser {
    lateinit var app: Application
    private var active: Visit? = null

    private class Visit(val id: String) : ServiceConnection {
        private val page = java.util.concurrent.atomic.AtomicReference<String?>(null)
        val result: String? get() = page.get()
        private fun complete(value: String) { page.compareAndSet(null, value) }
        val receiver = object : ResultReceiver(Handler(Looper.getMainLooper())) {
            override fun onReceiveResult(resultCode: Int, resultData: Bundle?) {
                complete(resultData?.getString("page") ?: FAILED)
            }
        }
        override fun onServiceConnected(name: ComponentName, service: IBinder) = Unit
        override fun onServiceDisconnected(name: ComponentName) = complete(FAILED)
        override fun onBindingDied(name: ComponentName) = complete(FAILED)
        override fun onNullBinding(name: ComponentName) = complete(FAILED)
    }

    @Synchronized
    fun request(raw: String): String? = try {
        val data = JSONObject(raw)
        val id = data.getString("id")
        when (data.getString("op")) {
            "start" -> {
                check(active == null)
                val visit = Visit(id)
                val intent = Intent(app, BrowserService::class.java)
                    .putExtra("receiver", visit.receiver)
                    .putExtra("request", raw)
                if (runCatching { app.bindService(intent, visit, Context.BIND_AUTO_CREATE) }.getOrDefault(false)) {
                    active = visit
                    null
                } else {
                    // Android can register the ServiceConnection even when bindService returns false.
                    runCatching { app.unbindService(visit) }
                    FAILED
                }
            }
            "poll" -> checkNotNull(active?.takeIf { it.id == id }).result
            "stop" -> {
                active?.takeIf { it.id == id }?.let {
                    active = null
                    app.unbindService(it)
                }
                null
            }
            else -> FAILED
        }
    } catch (_: Exception) { FAILED }
}

// Only the private :browse process loads the WebView provider or sets its global proxy.
class BrowserService : Service() {
    private val main = Handler(Looper.getMainLooper())
    private var receiver: ResultReceiver? = null
    private var view: WebView? = null
    private var generation = 0

    @Suppress("DEPRECATION")
    override fun onBind(intent: Intent): IBinder {
        exitHandler.removeCallbacks(exit)
        receiver = intent.getParcelableExtra("receiver")
        val token = ++generation
        main.postDelayed({ finish(FAILED) }, 29_000)
        runCatching {
            val request = JSONObject(intent.getStringExtra("request")!!)
            if (!WebViewFeature.isFeatureSupported(WebViewFeature.PROXY_OVERRIDE)) {
                finish(UNSUPPORTED)
            } else {
                val port = request.getInt("port")
                require(port in 1..65535)
                val proxy = ProxyConfig.Builder().addProxyRule("http://127.0.0.1:$port")
                    .removeImplicitRules().build()
                ProxyController.getInstance().setProxyOverride(proxy, { main.post(it) }) {
                    if (token == generation && receiver != null) {
                        runCatching { open(request) }.onFailure { finish(FAILED) }
                    }
                }
            }
        }.onFailure { finish(UNSUPPORTED) }
        return Binder()
    }

    @Suppress("SetJavaScriptEnabled")
    private fun open(request: JSONObject) {
        val url = request.getString("url")
        val desktopUrl = videoDesktopUrl(url)
        val browser = WebView(this)
        view = browser
        var navigation = url
        browser.settings.apply {
            allowFileAccess = false
            allowContentAccess = false
            javaScriptEnabled = true
            javaScriptCanOpenWindowsAutomatically = false
            mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
            mediaPlaybackRequiresUserGesture = true
            loadsImagesAutomatically = false
            cacheMode = WebSettings.LOAD_NO_CACHE
            setGeolocationEnabled(false)
            if (desktopUrl != null) {
                videoDesktopUserAgent(userAgentString)?.let {
                    userAgentString = it
                    navigation = desktopUrl
                }
            }
        }
        CookieManager.getInstance().setAcceptCookie(false)
        browser.setDownloadListener { _, _, _, _, _ -> finish(FAILED) }
        browser.webViewClient = object : WebViewClient() {
            private var started = false
            override fun shouldOverrideUrlLoading(v: WebView, request: WebResourceRequest): Boolean =
                request.url.scheme != "https" || request.url.port !in listOf(-1, 443)

            override fun onReceivedError(v: WebView, request: WebResourceRequest, error: WebResourceError) {
                if (request.isForMainFrame && v === view) finish(FAILED)
            }
            override fun onRenderProcessGone(v: WebView, detail: RenderProcessGoneDetail): Boolean {
                if (v === view) finish(FAILED)
                return true
            }
            override fun onPageFinished(v: WebView, url: String) {
                if (started || v !== view || !url.startsWith("https://")) return
                started = true
                for (step in 1..3) main.postDelayed({
                    if (v !== view) return@postDelayed
                    if (step < 3) v.evaluateJavascript("window.scrollBy(0, innerHeight * 0.85)", null)
                    else prepareVideo(v, request, remaining = 5)
                }, step * 850L)
            }
        }
        // An unattached view does not get a layout pass from an Activity.
        val width = resources.displayMetrics.widthPixels.coerceIn(720, 1440)
        browser.measure(
            android.view.View.MeasureSpec.makeMeasureSpec(width, android.view.View.MeasureSpec.EXACTLY),
            android.view.View.MeasureSpec.makeMeasureSpec(width * 2, android.view.View.MeasureSpec.EXACTLY)
        )
        browser.layout(0, 0, width, width * 2)
        browser.loadUrl(navigation)
    }

    private fun prepareVideo(browser: WebView, request: JSONObject, remaining: Int) {
        if (browser !== view) return
        browser.evaluateJavascript(request.getString("prepare_video")) { ready ->
            if (browser !== view) return@evaluateJavascript
            if (ready != "false" || remaining <= 1) snapshot(browser, request, retries = 4)
            else main.postDelayed({ prepareVideo(browser, request, remaining - 1) }, 600)
        }
    }

    private fun snapshot(browser: WebView, request: JSONObject, retries: Int) {
        if (browser !== view) return
        browser.evaluateJavascript(request.getString("script")) { raw ->
            if (browser !== view) return@evaluateJavascript
            val page = raw?.takeIf { it.length <= 65536 }
            val empty = page != null && runCatching { JSONObject(page).opt("text") == "" }.getOrDefault(false)
            if (empty && retries > 0) main.postDelayed({ snapshot(browser, request, retries - 1) }, 500)
            else finish(page ?: FAILED)
        }
    }

    private fun finish(page: String) {
        val reply = receiver ?: return
        receiver = null
        main.removeCallbacksAndMessages(null)
        val browser = view
        view = null
        runCatching { browser?.stopLoading() }
        runCatching { browser?.onPause() }
        runCatching { browser?.webViewClient = WebViewClient() }
        runCatching { browser?.removeAllViews() }
        val result = if (runCatching { browser?.destroy() }.isSuccess) page else FAILED
        reply.send(0, Bundle().apply { putString("page", result) })
    }

    override fun onUnbind(intent: Intent): Boolean {
        finish(FAILED)
        return false
    }

    override fun onDestroy() {
        finish(FAILED)
        super.onDestroy()
        // Android may otherwise cache the provider's native heap after destroy().
        exitHandler.postDelayed(exit, 500)
    }

    private companion object {
        val exitHandler = Handler(Looper.getMainLooper())
        val exit = Runnable { android.os.Process.killProcess(android.os.Process.myPid()) }
    }
}
