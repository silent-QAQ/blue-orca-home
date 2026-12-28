package com.blueorca.home

import android.util.Base64
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.size
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.coroutines.launch
import kotlinx.coroutines.delay
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.coroutines.CancellationException
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.material3.HorizontalDivider
import androidx.compose.foundation.text.selection.SelectionContainer
import org.json.JSONObject

private fun townContext(base: String, accountBase: String): ByteArray =
    if (accountBase.isBlank()) "blue-orca-town-session-v2:${base.trim()}".toByteArray()
    else "blue-orca-town-session-v3:${base.trim()}\n${accountBase.trim()}".toByteArray()

private data class TownTokens(val access: String, val refresh: String)

private fun readTownTokens(prefs: android.content.SharedPreferences): TownTokens {
    val encoded = prefs.getString("token_envelope", null) ?: return TownTokens("", "")
    val envelope = runCatching { Base64.decode(encoded, Base64.NO_WRAP) }.getOrNull()
        ?: return TownTokens("", "")
    val plain = runCatching { ProviderKey().decrypt(townContext(
        prefs.getString("base", "").orEmpty(), prefs.getString("account_base", "").orEmpty()), envelope) }.getOrNull()
        ?: return TownTokens("", "")
    return try {
        val text = plain.decodeToString()
        val json = runCatching { JSONObject(text) }.getOrNull()
        if (json == null) TownTokens(text, "")
        else TownTokens(json.optString("access"), json.optString("refresh"))
    } finally {
        plain.fill(0)
    }
}

private fun writeTownTokens(prefs: android.content.SharedPreferences, base: String, accountBase: String, access: String, refresh: String) {
    val raw = JSONObject().put("access", access).put("refresh", refresh).toString().toByteArray()
    val envelope = try {
        ProviderKey(raw).use { it.seal(townContext(base, accountBase)) } ?: error("无法保存登录，请检查设备密钥")
    } finally { raw.fill(0) }
    prefs.edit()
        .putString("base", base.trim())
        .putString("account_base", accountBase.trim())
        .putString("token_envelope", Base64.encodeToString(envelope, Base64.NO_WRAP))
        .remove("token")
        .apply()
}

private enum class SocialSection(val title: String) {
    Town("AI 小镇"), Home("家园"), Village("村庄"), Market("市场"), Friends("好友"), Private("私聊"), Hall("大厅"),
    Help("求助帖"), Board("留言板"), Coop("好友委托"), Community("社区"), Profile("社交资料"), Inbox("通知与账本")
}

internal typealias TownAct = (String, JSONObject) -> Unit
internal fun townData(vararg fields: Pair<String, Any?>) = JSONObject().apply {
    fields.forEach { (key, value) -> put(key, value ?: JSONObject.NULL) }
}

@Composable
internal fun SocialPage() {
    val context = LocalContext.current
    val prefs = remember(context) { context.getSharedPreferences("town_session", android.content.Context.MODE_PRIVATE) }
    val savedTokens = remember(prefs) { readTownTokens(prefs) }
    var base by rememberSaveable { mutableStateOf(prefs.getString("base", "").orEmpty()) }
    var accountBase by rememberSaveable { mutableStateOf(prefs.getString("account_base", "").orEmpty()) }
    var token by remember { mutableStateOf(savedTokens.access) }
    var refreshToken by remember { mutableStateOf(savedTokens.refresh) }
    var section by rememberSaveable { mutableStateOf(SocialSection.Town) }
    var status by remember { mutableStateOf("") }
    var snapshot by remember { mutableStateOf<TownSnapshot?>(null) }
    var frontierWorlds by remember { mutableStateOf<JSONObject?>(null) }
    var frontierState by remember { mutableStateOf<JSONObject?>(null) }
    var controlOpen by remember { mutableStateOf(false) }
    var frontierControl by remember { mutableStateOf<JSONObject?>(null) }
    var agentKeys by remember { mutableStateOf<List<JSONObject>?>(null) }
    var freshAgentKey by remember { mutableStateOf<String?>(null) }
    var frontierLayer by rememberSaveable { mutableStateOf("exterior") }
    var frontierCanvas by remember { mutableStateOf<JSONObject?>(null) }
    var frontierPreview by remember { mutableStateOf<JSONObject?>(null) }
    var frontierAppearance by remember { mutableStateOf<JSONObject?>(null) }
    var frontierTravel by remember { mutableStateOf<JSONObject?>(null) }
    var frontierLivestock by remember { mutableStateOf<JSONObject?>(null) }
    var frontierRentals by remember { mutableStateOf<JSONObject?>(null) }
    var frontierCatalog by remember { mutableStateOf<JSONObject?>(null) }
    var frontierHelp by remember { mutableStateOf<FrontierHelp?>(null) }
    var frontierMarket by remember { mutableStateOf<FrontierMarket?>(null) }
    var frontierVillage by remember { mutableStateOf<JSONObject?>(null) }
    var legacy by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var feed by remember { mutableStateOf<TownFeed?>(null) }
    var peer by rememberSaveable { mutableStateOf("") }
    var board by rememberSaveable { mutableStateOf("") }
    var layer by rememberSaveable { mutableStateOf(0) }
    var blueprint by remember { mutableStateOf<TownBlueprint?>(null) }
    val canvasDrafts = remember { mutableStateMapOf<String, FrontierDraft>() }
    val drafts = remember { mutableStateMapOf<String, TownDraft>() }
    val messages = remember { mutableStateMapOf<String, String>() }
    var bio by remember { mutableStateOf<String?>(null) }
    var amount by remember { mutableStateOf("") }
    var panel by remember { mutableStateOf<JSONObject?>(null) }
    var contacts by remember { mutableStateOf<List<JSONObject>>(emptyList()) }
    var topic by rememberSaveable { mutableStateOf("daily") }
    var ledger by rememberSaveable { mutableStateOf(false) }
    var historyBefore by remember { mutableStateOf<Long?>(null) }
    var orderAfter by remember { mutableStateOf<String?>(null) }
    var claimAfter by remember { mutableStateOf<String?>(null) }
    var villageAfter by remember { mutableStateOf<String?>(null) }
    var eventCursor by remember { mutableStateOf<Long?>(null) }
    var privateUnread by remember { mutableIntStateOf(0) }
    var inboxUnread by remember { mutableIntStateOf(0) }
    var badgeRefreshAt by remember { mutableStateOf(0L) }
    var before by remember { mutableStateOf<Long?>(null) }
    val scope = rememberCoroutineScope()
    val scroll = rememberScrollState()

    fun api() = TownApi(base.trim(), token, accountBase)
    fun saveSession(login: TownLogin) {
        writeTownTokens(prefs, base, accountBase, login.accessToken, login.refreshToken)
        token = login.accessToken
        refreshToken = login.refreshToken
    }
    fun clearSession() {
        token = ""
        refreshToken = ""
        snapshot = null
        frontierWorlds = null
        frontierState = null
        controlOpen = false
        agentKeys = null
        freshAgentKey = null
        frontierControl = null
        frontierLayer = "exterior"
        frontierCanvas = null
        frontierPreview = null
        frontierAppearance = null
        frontierTravel = null
        frontierLivestock = null
        frontierRentals = null
        frontierCatalog = null
        frontierHelp = null
        frontierMarket = null
        historyBefore = null
        orderAfter = null
        claimAfter = null
        villageAfter = null
        eventCursor = null
        privateUnread = 0
        inboxUnread = 0
        badgeRefreshAt = 0L
        frontierVillage = null
        legacy = false
        panel = null
        contacts = emptyList()
        feed = null
        blueprint = null
        peer = ""
        board = ""
        layer = 0
        amount = ""
        bio = null
        before = null
        topic = "daily"
        canvasDrafts.clear()
        drafts.clear()
        messages.clear()
        section = SocialSection.Town
        prefs.edit().remove("token_envelope").remove("token").apply()
    }
    suspend fun authenticated(block: suspend (TownApi) -> Unit) {
        try {
            block(api())
        } catch (e: TownFailure) {
            if (e.status != 401) throw e
            if (refreshToken.isBlank()) {
                clearSession()
                throw e
            }
            try {
                saveSession(TownApi(base, "", accountBase).refresh(refreshToken))
                block(api())
            } catch (retry: TownFailure) {
                if (retry.status == 401) clearSession()
                throw retry
            }
        }
    }
    suspend fun reload() = authenticated { town ->
        if (!legacy && frontierWorlds == null) {
            try {
                frontierWorlds = town.frontier("worlds")
                if (section !in listOf(SocialSection.Town, SocialSection.Help, SocialSection.Home,
                    SocialSection.Village, SocialSection.Profile, SocialSection.Market, SocialSection.Hall,
                    SocialSection.Friends, SocialSection.Private, SocialSection.Board, SocialSection.Community, SocialSection.Inbox)) section = SocialSection.Town
            } catch (e: TownFailure) {
                if (e.status != 404) throw e
                legacy = true
            }
        }
        if (frontierWorlds != null) {
            val previousVenue = frontierState?.optJSONObject("location")?.nullableString("market_venue_id")
            frontierState = try {
                town.frontier("game/state")
            } catch (e: TownFailure) {
                if (e.code != "NOT_JOINED") throw e
                null
            }
            if (previousVenue != frontierState?.optJSONObject("location")?.nullableString("market_venue_id")) {
                orderAfter = null
                claimAfter = null
            }
            frontierAppearance = if (frontierState == null || section == SocialSection.Profile) town.frontier("game/appearance") else null
            if (frontierState != null && section == SocialSection.Profile) agentKeys = town.agentKeys()
            frontierTravel = if (section == SocialSection.Town && frontierState != null) {
                if (frontierState?.optJSONObject("location")?.nullableString("tower_id") == null) villageAfter = null
                town.frontier("game/travel" + (villageAfter?.let { "?after=${android.net.Uri.encode(it)}" } ?: ""))
            } else null
            frontierControl = if (section == SocialSection.Town && frontierState != null) {
                try {
                    town.frontier("game/control")
                } catch (e: TownFailure) {
                    if (e.status != 404) throw e
                    null
                }
            } else null
            frontierCatalog = if (section in listOf(SocialSection.Town, SocialSection.Market, SocialSection.Home, SocialSection.Help, SocialSection.Community) && frontierState != null)
                town.frontier("game/catalog") else null
            val home = frontierState?.optJSONObject("home")
            frontierRentals = if (section == SocialSection.Home && frontierState != null)
                town.frontier("game/home/rentals") else null
            frontierLivestock = if (section == SocialSection.Home && home != null)
                town.frontier("game/livestock") else null
            frontierCanvas = if (section == SocialSection.Home && home != null) {
                val layers = frontierCanvasLayers(home)
                if (frontierLayer !in layers) frontierLayer = layers.firstOrNull() ?: "exterior"
                town.frontier("game/home/canvas/$frontierLayer").also { latest ->
                    if (frontierPreview != null && currentCanvasPreview(latest, frontierPreview) == null) {
                        frontierPreview = null
                        status = "作品已更新，请查看最新版后重新选择历史版本。"
                    }
                }
            } else null
            frontierHelp = if (section == SocialSection.Help && frontierState != null) {
                FrontierHelp(
                    town.frontier("social/help"),
                    town.frontier("game/commissions"),
                    town.frontier("game/processing"),
                    town.frontier("game/production"),
                    town.frontier("game/tasks"),
                )
            } else null
            frontierMarket = if (section == SocialSection.Market && frontierState != null) {
                val location = frontierState!!.getJSONObject("location")
                val venueId = location.optString("market_venue_id").takeUnless { it.isBlank() || it == "null" }
                if (venueId == null) null else FrontierMarket(
                    official = if (location.optString("tower_id").isNotBlank() && location.optString("tower_id") != "null")
                        town.frontier("game/market") else null,
                    venue = town.frontier("game/market/venues/$venueId?limit=50" +
                        (orderAfter?.let { "&after=$it" } ?: "") + (claimAfter?.let { "&claim_after=$it" } ?: "")))
            } else null
            panel = if (frontierState == null) null else when (section) {
                SocialSection.Community -> town.frontier("community/$topic")
                SocialSection.Inbox -> town.frontier("game/${if (ledger) "ledger" else "inbox"}?limit=50" +
                    (historyBefore?.let { "&before=$it" } ?: ""))
                else -> null
            }
            val needsVillage = section == SocialSection.Village ||
                (section == SocialSection.Town && home == null) ||
                (section == SocialSection.Home && home != null && home.optInt("level") < 16)
            frontierVillage = if (needsVillage && frontierState != null)
                town.frontier("game/village") else null
            feed = if (frontierState != null) when (section) {
                SocialSection.Hall, SocialSection.Friends, SocialSection.Community -> town.frontierFeed("hall")
                SocialSection.Help -> town.frontierFeed("help")
                SocialSection.Private -> if (peer.isBlank()) town.frontierFeed("hall")
                    else town.frontierFeed("dm", peer)
                SocialSection.Board -> town.frontierFeed("board", board.ifBlank {
                    frontierState!!.optString("resident_id")
                })
                else -> null
            } else null
            feed?.let { privateUnread = it.members.sumOf { member -> member.unread } }
            if (section == SocialSection.Inbox && !ledger) inboxUnread = panel?.optInt("unread") ?: 0
            val now = android.os.SystemClock.elapsedRealtime()
            if (frontierState != null && now >= badgeRefreshAt) {
                badgeRefreshAt = now + 60_000L
                try {
                    if (section != SocialSection.Inbox || ledger)
                        inboxUnread = town.frontier("game/inbox?limit=1").optInt("unread")
                    if (feed == null) privateUnread = town.frontierFeed("hall").members.sumOf { it.unread }
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    // Badge updates are optional; retain the last known counts while offline.
                }
            }
            return@authenticated
        }
        val s = town.state(join = snapshot == null)
        snapshot = s
        when (section) {
            SocialSection.Hall, SocialSection.Friends -> feed = town.feed("hall")
            SocialSection.Help -> feed = town.feed("help")
            SocialSection.Board -> feed = town.feed("board", board.ifBlank { s.map.self.id })
            SocialSection.Private -> feed = if (peer.isBlank()) town.feed("hall") else town.feed("dm", peer)
            SocialSection.Home -> blueprint = town.blueprint(layer)
            SocialSection.Market -> panel = town.market(before)
            SocialSection.Coop -> panel = town.coop()
            SocialSection.Community -> {
                if (topic == "school" || topic == "calendar") contacts = town.coop().rows("friends")
                panel = town.community(topic)
            }
            else -> Unit
        }
    }
    fun runTown(quiet: Boolean = false, block: suspend () -> Unit) {
        if (busy) return
        busy = true
        if (!quiet) status = ""
        scope.launch {
            try {
                block()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                status = e.message ?: "小镇服务暂时不可用，请重试"
            } finally {
                busy = false
            }
        }
    }
    suspend fun refreshAfterWrite() {
        status = "已保存"
        try {
            reload()
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            status = "已提交，刷新失败，请刷新查看结果：${e.message.orEmpty()}"
        }
    }
    fun navigate(next: SocialSection) {
        if (busy) return
        if (next != section) {
            freshAgentKey = null
            agentKeys = null
            historyBefore = null
            orderAfter = null
            claimAfter = null
            villageAfter = null
        }
        section = next
        frontierPreview = null
        panel = null
        feed = null
        blueprint = null
        runTown { scroll.scrollTo(0); reload() }
    }
    val messageKey = when (section) {
        SocialSection.Private -> "dm:$peer"
        SocialSection.Board -> "board:$board"
        else -> section.name
    }
    fun action(type: String, payload: JSONObject) {
        val key = java.util.UUID.randomUUID()
        val sent = payload.optString("text")
        runTown {
            authenticated { it.action(type, payload, key) }
            if ((type == "say" || type == "offer") && messages[messageKey]?.trim() == sent) {
                messages.remove(messageKey)
                if (section == SocialSection.Help) amount = ""
            }
            if (type == "bio" && bio == sent) bio = null
            if (type == "design" || type == "restore") {
                drafts.remove("home:$layer")
                blueprint = null
            }
            if (type == "cooperate") payload.optJSONObject("task")?.let {
                if (it.has("id")) drafts.remove("job:${it.optLong("id")}")
            }
            if (type == "market") before = null
            val op = payload.optJSONObject("task")?.optString("op")
            if (type == "community" && op == "enter") {
                section = SocialSection.Town
                scroll.scrollTo(0)
            }
            if (section == SocialSection.Market || section == SocialSection.Community || section == SocialSection.Coop) panel = null
            if (type == "read" || type == "relation" || type == "bounty" || type == "close") feed = null
            refreshAfterWrite()
        }
    }

    val spritePrefs = remember(context) {
        context.getSharedPreferences("town_sprites", android.content.Context.MODE_PRIVATE)
    }
    val spriteKey = snapshot?.let { townSpriteKey(base, it.map.self.id) }
    var localSprite by remember(spriteKey) {
        mutableStateOf(spriteKey?.let { spritePrefs.getString(it, null) })
    }
    fun saveLocalSprite(key: String, png: ByteArray?) {
        val encoded = png?.let { Base64.encodeToString(it, Base64.NO_WRAP) }
        spritePrefs.edit().putString(key, encoded).apply()
        localSprite = encoded
    }

    var pickerOwner by rememberSaveable { mutableStateOf<String?>(null) }
    val spritePicker = rememberLauncherForActivityResult(ActivityResultContracts.GetContent()) { uri ->
        val owner = pickerOwner
        pickerOwner = null
        val current = snapshot
        if (uri != null && current != null && owner != null && owner == spriteKey) {
            // A 401 during the subsequent state fetch must not upload the file a second time.
            var uploaded = false
            runTown {
                if (!uploaded) {
                    val data = withContext(Dispatchers.IO) {
                        val bytes = context.contentResolver.openInputStream(uri)?.use { readTownSprite(it) }
                            ?: error("无法读取所选图片")
                        require(decodeSprite(bytes) != null) { "请选择有效的 32×32 像素 PNG 图片" }
                        bytes
                    }
                    if (current.uploads) {
                        authenticated { it.uploadSprite(data) }
                        uploaded = true
                    } else {
                        saveLocalSprite(owner, data)
                    }
                }
                if (uploaded) refreshAfterWrite()
            }
        }
    }


    LaunchedEffect(Unit) { if (token.isNotBlank()) runTown { reload() } }
    LaunchedEffect(section, token, frontierState?.optString("resident_id")) {
        val live = section in listOf(SocialSection.Town, SocialSection.Hall, SocialSection.Private)
        if (!live && (frontierState == null || section == SocialSection.Profile || section == SocialSection.Home)) return@LaunchedEffect
        val updates = Channel<Unit>(Channel.CONFLATED)
        if (frontierState != null) {
            val social = section in listOf(SocialSection.Hall, SocialSection.Private, SocialSection.Friends, SocialSection.Board)
            launch { listenTown(base, token, social) { updates.trySend(Unit) } }
        }
        var ticks = 0
        while (token.isNotBlank()) {
            val pushed = withTimeoutOrNull(12_000L) { updates.receive() } != null
            if (pushed) delay(600L)
            while (busy) delay(200L)
            if (snapshot == null && frontierState == null) continue
            runTown(quiet = true) {
                if (frontierState == null) reload() else {
                    var cursor = eventCursor
                    var changed = pushed
                    var pages = 0
                    var more: Boolean
                    do {
                        more = false
                        authenticated { client ->
                            val response = client.frontier("game/events" + (cursor?.let { "?after=$it" } ?: ""))
                            val previous = cursor ?: -1L
                            val reset = response.optBoolean("reset")
                            val high = response.getLong("cursor")
                            val newItems = response.rows("items").distinctBy { it.getLong("cursor_id") }
                                .any { it.getLong("cursor_id") > previous }
                            changed = changed || reset || newItems
                            cursor = if (reset) high else maxOf(previous, high)
                            more = response.optBoolean("has_more") && high > previous
                        }
                        pages++
                    } while (more && pages < 4)
                    ticks++
                    if (changed || ticks >= (if (live) 1 else 5)) {
                        reload()
                        ticks = 0
                    }
                    eventCursor = cursor
                }
            }
        }
    }
    Column(Modifier.fillMaxSize().padding(horizontal = 16.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp)) {
        TownRow {
            SidebarButton()
            Text("AI 小镇", style = MaterialTheme.typography.titleLarge)
            if (token.isNotBlank()) {
                TextButton({ runTown { reload() } }, enabled = !busy) { Text(if (busy) "同步中…" else "刷新") }
                TextButton({ runTown {
                    try { authenticated { it.logout() } } finally { clearSession() }
                } }, enabled = !busy) { Text("退出账号") }
            }
        }
        if (token.isNotBlank()) TownRow {
            SocialSection.entries.filter { frontierWorlds == null || it in listOf(
                SocialSection.Town, SocialSection.Help, SocialSection.Home, SocialSection.Village,
                SocialSection.Profile, SocialSection.Market, SocialSection.Hall, SocialSection.Friends,
                SocialSection.Private, SocialSection.Board, SocialSection.Community, SocialSection.Inbox
            ) }.forEach { tab ->
                val count = when (tab) {
                    SocialSection.Private -> snapshot?.unread ?: privateUnread
                    SocialSection.Inbox -> snapshot?.map?.inbox?.size ?: inboxUnread
                    else -> null
                } ?: 0
                FilterChip(section == tab, { navigate(tab) }, { Text(tab.title + if (count > 0) " $count" else "") }, enabled = !busy)
            }
        }
        if (status.isNotBlank()) Text(status, color = MaterialTheme.colorScheme.primary, maxLines = 3)
        Column(Modifier.weight(1f).verticalScroll(scroll), verticalArrangement = Arrangement.spacedBy(10.dp)) body@{
            if (token.isBlank()) {
                ChatCard {
                    TownLoginPanel(base, { base = it }, accountBase, { accountBase = it }, busy) { mode, email, pass, name, code, next ->
                        runTown {
                            val client = TownApi(base, "", accountBase)
                            if (mode == TownAuth.Login) {
                                saveSession(client.login(email.trim(), pass))
                                reload()
                            } else {
                                val required = client.account(mode, email, pass, name, code)
                                val dest = when (mode) {
                                    TownAuth.Forgot -> TownAuth.Reset
                                    TownAuth.Register, TownAuth.Resend -> if (required) TownAuth.Verify else TownAuth.Login
                                    else -> TownAuth.Login
                                }
                                next(dest)
                                status = when (dest) {
                                    TownAuth.Verify -> "请查收邮箱验证码，15 分钟内有效。"
                                    TownAuth.Reset -> "如已注册并验证，请查收重置验证码。"
                                    else -> "请使用邮箱和密码登录。"
                                }
                            }
                        }
                    }
                }
                return@body
            }
            frontierWorlds?.let { worlds ->
                val state = frontierState
                val appearance = frontierAppearance
                if ((section == SocialSection.Profile || state == null) && appearance != null) {
                    FrontierAppearancePanel(appearance, busy,
                        upload = { png, complete -> runTown { authenticated { complete(it.frontierUpload(png)) } } },
                        publish = { args ->
                            val payload = townData("type" to "appearance.publish", "key" to java.util.UUID.randomUUID().toString(),
                                "expected_version" to appearance.getLong("appearance_version"), "args" to args)
                            runTown { authenticated { it.frontier("game/action", payload) }; refreshAfterWrite() }
                        })
                }
                if (state == null) {
                    if (appearance != null) FrontierJoin(worlds, busy, appearance.optJSONObject("appearance") != null) { world, tower ->
                        val payload = townData("key" to java.util.UUID.randomUUID().toString(), "world_id" to world,
                            "tower_id" to tower, "appearance_version" to appearance.getLong("appearance_version"))
                        runTown { authenticated { it.frontier("game/join", payload) }; refreshAfterWrite() }
                    }
                } else {
                    val place = state.getJSONObject("location")
                    Text("${place.optString("world_id")} · ${place.optInt("x")}, ${place.optInt("y")} · ${state.getJSONObject("wallet").optLong("available_coins")} 鲸币")
                    fun perform(type: String, args: JSONObject, revision: Long) {
                        val payload = townData("type" to type, "key" to java.util.UUID.randomUUID().toString(),
                            "expected_version" to revision, "args" to args)
                        runTown { authenticated { it.frontier("game/action", payload) }; refreshAfterWrite() }
                    }
                    fun performLatest(type: String, args: JSONObject) {
                        runTown {
                            var revision = state.getLong("revision")
                            authenticated { revision = it.frontier("game/state").getLong("revision") }
                            val payload = townData("type" to type, "key" to java.util.UUID.randomUUID().toString(),
                                "expected_version" to revision, "args" to args)
                            authenticated { it.frontier("game/action", payload) }
                            if (type == "social.say" && messages[messageKey]?.trim() == args.optString("text"))
                                messages.remove(messageKey)
                            refreshAfterWrite()
                        }
                    }
                    if (section == SocialSection.Profile) {
                        FrontierSocialProfile(state, busy, ::performLatest)
                        FrontierAgentKeys(agentKeys, freshAgentKey, busy, { freshAgentKey = null },
                            create = { name, scopes ->
                                runTown {
                                    authenticated { freshAgentKey = it.createAgentKey(name, scopes) }
                                    authenticated { agentKeys = it.agentKeys() }
                                }
                            },
                            revoke = { id ->
                                runTown {
                                    authenticated { it.revokeAgentKey(id) }
                                    freshAgentKey = null
                                    authenticated { agentKeys = it.agentKeys() }
                                }
                            })
                    } else if (section == SocialSection.Home) {
                        val home = state.optJSONObject("home")
                        frontierRentals?.let { data ->
                            FrontierRentals(data, state, busy) { type, args -> perform(type, args, state.getLong("revision")) }
                        }
                        if (home != null && home.optInt("level") < 16) {
                            FrontierExpansion(state, frontierVillage, busy, preview = { left, up, accept ->
                                runTown {
                                    authenticated { client ->
                                        accept(client.frontier("game/home/expansion?expand_left=$left&expand_up=$up"))
                                    }
                                }
                            }, perform = ::perform)
                        }
                        frontierLivestock?.let { data ->
                            FrontierLivestock(data, frontierCatalog, busy) { type, args -> perform(type, args, data.getLong("revision")) }
                        }
                        if (home == null) Text("建立自己的家园后，可在这里编辑外观和室内作品。")
                        else frontierCanvas?.let { canvas ->
                            FrontierCanvasPanel(home, canvas, frontierPreview, busy, canvasDrafts,
                                select = { next ->
                                    runTown {
                                        authenticated { client ->
                                            frontierCanvas = client.frontier("game/home/canvas/$next")
                                            frontierLayer = next
                                            frontierPreview = null
                                        }
                                    }
                                },
                                loadOlder = { cursor ->
                                    runTown {
                                        authenticated { client ->
                                            val page = client.frontier("game/home/canvas/$frontierLayer?before=$cursor")
                                            val combined = appendCanvasHistory(canvas, page)
                                            if (combined != null) frontierCanvas = combined
                                            else {
                                                status = "历史列表已变化，已回到最新版本。"
                                                frontierCanvas = client.frontier("game/home/canvas/$frontierLayer")
                                            }
                                        }
                                    }
                                },
                                preview = { sequence ->
                                    if (sequence == null) frontierPreview = null
                                    else runTown {
                                        authenticated { client ->
                                            val response = client.frontier("game/home/canvas/$frontierLayer?sequence=$sequence")
                                            frontierPreview = response.takeIf {
                                                currentCanvasPreview(canvas, it)?.optLong("sequence") == sequence
                                            }
                                        }
                                        if (frontierPreview == null) {
                                            status = "作品已更新，请查看最新版后重新选择历史版本。"
                                            reload()
                                        }
                                    }
                                },
                                act = { type, args ->
                                    val version = canvas.getLong("version")
                                    val submitted = if (type == "home.save") canvasDrafts[canvas.getString("layer")] else null
                                    if (busy) return@FrontierCanvasPanel
                                    val sent = submitted?.beginSave().orEmpty()
                                    val payload = townData("type" to type, "key" to java.util.UUID.randomUUID().toString(),
                                        "expected_version" to version, "args" to args)
                                    runTown {
                                        try {
                                            val result = canvasWrite(payload) { path, body ->
                                                lateinit var reply: JSONObject
                                                authenticated { reply = it.frontier(path, body) }
                                                reply
                                            }
                                            submitted?.acknowledgeSave(sent, result, canvasDrafts)
                                        } catch (e: TownFailure) {
                                            if (e.code != "VERSION_CONFLICT") throw e
                                            frontierPreview = null
                                            status = if (type == "home.restore") "作品已更新，未恢复。请重新预览。"
                                                else "作品已更新，未保存。请检查本机草稿。"
                                            reload()
                                            return@runTown
                                        } finally {
                                            submitted?.finishSave(canvasDrafts)
                                        }
                                        frontierCanvas = null
                                        frontierPreview = null
                                        refreshAfterWrite()
                                    }
                                })
                        }
                    } else if (section == SocialSection.Help) frontierHelp?.let { help ->
                        FrontierWorkbench(help.workbench, state, frontierCatalog, busy) { type, args ->
                            perform(type, args, help.workbench.getLong("revision"))
                        }
                        FrontierHelpPanel(
                            state.optString("resident_id"),
                            help,
                            busy,
                            state,
                            frontierCatalog,
                            preview = { id, runs, receive ->
                                runTown {
                                    authenticated { client ->
                                        receive(client.frontier("game/production/preview/${android.net.Uri.encode(id)}/$runs"))
                                    }
                                }
                            },
                            act = { type, args -> perform(type, args, help.orders.getLong("revision")) },
                            taskAct = ::performLatest,
                        )
                        feed?.let { data ->
                            FrontierSocialPanel(
                                state,
                                "help",
                                data,
                                busy,
                                peer,
                                board,
                                messages[messageKey].orEmpty(),
                                { messages[messageKey] = it },
                                ::performLatest,
                                { peer = it; navigate(SocialSection.Private) },
                                { board = it; navigate(SocialSection.Board) },
                            )
                        }
                    } else if (section == SocialSection.Community) {
                        TownRow {
                            for ((key, label) in townTopics) FilterChip(topic == key, {
                                topic = key
                                navigate(SocialSection.Community)
                            }, { Text(label) }, enabled = !busy)
                        }
                        panel?.let { data -> frontierCatalog?.let { catalog ->
                            androidx.compose.runtime.key(topic) {
                                FrontierCommunity(state, catalog, topic, data, feed?.members.orEmpty(), busy, ::performLatest)
                            }
                        } }
                    } else if (section == SocialSection.Inbox) {
                        FrontierHistory(panel, ledger, historyBefore, busy, ::performLatest) { showLedger, cursor ->
                            ledger = showLedger
                            historyBefore = cursor
                            navigate(SocialSection.Inbox)
                        }
                    } else if (section == SocialSection.Market) {
                        val market = frontierMarket
                        if (market == null) Text("交易需要在传送塔或已开放的村庄集市范围内办理。")
                        else frontierCatalog?.let { catalog ->
                            FrontierMarketPanel(state, market, catalog, busy, orderAfter, claimAfter, { orders, claims ->
                                orderAfter = orders
                                claimAfter = claims
                                navigate(SocialSection.Market)
                            }) { type, args -> perform(type, args, state.getLong("revision")) }
                        }
                    } else if (section == SocialSection.Village) frontierVillage?.let { village ->
                        FrontierVillagePanel(village, state, state.optString("resident_id"), busy) { type, args ->
                            perform(type, args, state.getLong("revision"))
                        }
                    } else if (section == SocialSection.Town) frontierTravel?.let { travel ->
                        if (!controlOpen) frontierControl?.optJSONObject("control")?.let { control ->
                            if (control.optBoolean("lease_active")) {
                                Text("正在旁观 Agent · 可展开控制面板给出建议")
                                control.nullableString("reason")?.takeIf { it.isNotBlank() }?.let { Text("决策依据：$it") }
                            }
                        }
                        TextButton({
                            controlOpen = !controlOpen
                            if (controlOpen && frontierControl == null) runTown { reload() }
                        }, enabled = !busy) {
                            Text(if (controlOpen) "收起 Agent 控制" else "Agent 控制与额度")
                        }
                        if (controlOpen) {
                            val control = frontierControl
                            if (control == null) {
                                Text(if (busy) "正在读取控制状态…" else "未能读取控制状态，请刷新或检查小镇服务版本。")
                            } else {
                                FrontierControlPanel(control, busy) { type, args ->
                                    perform(type, args, state.getLong("revision"))
                                }
                            }
                        }
                        val fieldAction: TownAct = { type, args -> perform(type, args, state.getLong("revision")) }
                        FrontierWorkStatus(state, busy, fieldAction)
                        FrontierMap(base, token, state, travel.rows("towers"), spriteFetch = { api().frontierSprite(it) }, selection = { target ->
                            FrontierSite(target, state, frontierVillage, busy, fieldAction)
                            frontierCatalog?.let { catalog -> FrontierFarmPanel(target, state, catalog, busy, fieldAction) }
                        }) { path ->
                            // Polling never rotates the session; refresh stays serialized in runTown.
                            api().frontier(path)
                        }
                        FrontierSkillsPanel(state)
                        FrontierTravelPanel(travel, state, busy, villageAfter, { cursor ->
                            villageAfter = cursor
                            runTown { reload() }
                        }) { type, args ->
                            perform(type, args, travel.getLong("revision"))
                        }
                    } else if (section in listOf(
                            SocialSection.Hall, SocialSection.Friends, SocialSection.Private, SocialSection.Board,
                        )) feed?.let { data ->
                        val channel = when (section) {
                            SocialSection.Hall -> "hall"
                            SocialSection.Friends -> "friends"
                            SocialSection.Private -> "dm"
                            else -> "board"
                        }
                        FrontierSocialPanel(
                            state,
                            channel,
                            data,
                            busy,
                            peer,
                            board,
                            messages[messageKey].orEmpty(),
                            { messages[messageKey] = it },
                            ::performLatest,
                            { peer = it; navigate(SocialSection.Private) },
                            { board = it; navigate(SocialSection.Board) },
                        )
                    }
                }
                return@body
            }
            val s = snapshot ?: run { Text(if (busy) "正在进镇…" else "尚未进镇，请点刷新重试。"); return@body }
            val self = s.map.self.id
            Text("${s.town} · ${s.map.name} · ${s.x},${s.y} · ${s.coins} 鲸币", color = chatMuted)
            val act: TownAct = ::action
            when (section) {
                SocialSection.Town -> {
                    val sprites = rememberTownSprites(base, token, s, localSprite, true)
                    TownPlay(base, sprites, s, busy, act)
                }
                SocialSection.Profile -> {
                    SelectionContainer { Text("居民 ID：$self") }
                    OutlinedTextField(bio ?: s.bio, { bio = it }, Modifier.fillMaxWidth(), enabled = !busy, label = { Text("社交简介（最多 500 字）") })
                    Button({ action("bio", townData("text" to (bio ?: s.bio))) }, enabled = !busy && bio != null && (bio ?: "").length <= 500) { Text("保存资料") }
                    val sprites = rememberTownSprites(base, token, s, localSprite, false)
                    val custom = if (s.uploads) s.map.self.sprite != null else localSprite != null
                    Text(if (custom) "角色形象 · 自定义" else "角色形象 · 默认")
                    sprites.self?.let { Image(it.asImageBitmap(), "当前角色形象", Modifier.size(96.dp), filterQuality = FilterQuality.None) }
                    Text("32×32 像素 PNG，最多 64 KiB。选择后" + if (s.uploads) "将同步给小镇居民。" else "仅在本机生效。", color = chatMuted)
                    if (custom && !sprites.selfLoaded) Text("暂用默认形象，刷新可重试。", color = chatMuted)
                    TownRow {
                        Button({ pickerOwner = spriteKey; spritePicker.launch("image/png") }, enabled = !busy) { Text("选择形象") }
                        if (custom) TextButton({
                            if (s.uploads) action("reset_sprite", JSONObject())
                            else if (spriteKey != null) { saveLocalSprite(spriteKey, null); status = "已恢复默认形象" }
                        }, enabled = !busy) { Text("恢复默认") }
                    }
                }
                SocialSection.Home -> TownHomePanel(s, blueprint, layer, busy, drafts, act) {
                    layer = it
                    blueprint = null
                    runTown { reload() }
                }
                SocialSection.Market -> panel?.let { TownMarket(s, it, busy, act, before) { cursor ->
                    before = cursor
                    navigate(SocialSection.Market)
                } }
                SocialSection.Coop -> panel?.let { TownCoop(s, it, busy, drafts, act) }
                SocialSection.Community -> {
                    TownRow {
                        for ((key, label) in townTopics) FilterChip(topic == key, {
                            topic = key
                            navigate(SocialSection.Community)
                        }, { Text(label) }, enabled = !busy)
                    }
                    panel?.let { TownCommunity(s, topic, it, contacts, busy, act) }
                }
                SocialSection.Inbox -> {
                    Text("小镇通知", style = MaterialTheme.typography.titleMedium)
                    val notices = s.map.inbox
                    if (notices.isEmpty()) Text("暂无新通知")
                    else {
                        for (n in notices) Text("${n.optString("actor")} · ${n.optString("message")}")
                        Button({ action("acknowledge", townData("through" to notices.maxOf { it.getLong("id") })) }, enabled = !busy) { Text("本页标为已读") }
                    }
                    HorizontalDivider()
                    Text("最近收支", style = MaterialTheme.typography.titleMedium)
                    for (item in s.map.ledger) Text("${item.optString("reason")}  ${if (item.optLong("delta") > 0) "+" else ""}${item.optLong("delta")} · 余额 ${item.optLong("balance")}")
                }
                else -> feed?.let { data ->
                    val channel = when (section) {
                        SocialSection.Private -> "dm"
                        SocialSection.Help -> "help"
                        SocialSection.Board -> "board"
                        SocialSection.Hall -> "hall"
                        else -> "friends"
                    }
                    TownSocial(s, channel, data, busy, peer, board, messages[messageKey].orEmpty(),
                        { messages[messageKey] = it }, amount, { amount = it }, act,
                        { peer = it; navigate(SocialSection.Private) },
                        { board = it; navigate(SocialSection.Board) })
                }
            }
        }
    }
}
