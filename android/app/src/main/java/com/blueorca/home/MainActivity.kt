package com.blueorca.home

import android.content.Context
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private val Ink = Color(0xFF16384A)
private val Teal = Color(0xFF006D70)
private val Mist = Color(0xFFF3F7F9)
internal val palette = lightColorScheme(
    primary = Teal, onPrimary = Color.White, onSurface = Ink, onBackground = Ink,
    background = Mist, surface = Color.White, primaryContainer = Color(0xFFDAF1ED),
    onPrimaryContainer = Color(0xFF064C4C), secondary = Color(0xFF375B74),
    secondaryContainer = Color(0xFFE1EEF4), onSecondaryContainer = Color(0xFF193F54),
    surfaceVariant = Color(0xFFE7EFF3), onSurfaceVariant = Color(0xFF476172),
    outline = Color(0xFF829DA9), outlineVariant = Color(0xFFD8E5EB),
    surfaceContainer = Color(0xFFEAF2F5), surfaceContainerHigh = Color(0xFFF7FBFC)
)

class MainActivity : ComponentActivity() {
    private val home get() = (application as OrcaApplication).home
    private val linux by viewModels<LinuxWorkspace>()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        home.start()
        setContent {
            MaterialTheme(colorScheme = palette) {
                val status = home.status
                if (status is CoreStatus.Ready) AppPages(home, status) { linux }
                else Home(status, home::start)
            }
        }
    }

    override fun onStart() {
        super.onStart()
        home.foreground()
    }

    override fun onNewIntent(intent: android.content.Intent) {
        super.onNewIntent(intent)
        home.restoreBall()
    }

    override fun onStop() {
        if (!isChangingConfigurations) home.background()
        super.onStop()
    }

    override fun onDestroy() {
        if (isFinishing && !home.keepsRunningWithoutMainActivity()) home.exit()
        super.onDestroy()
    }
}

internal enum class AppPage(val title: String, val icon: String = "") {
    Chat("聊天", "M6 4 H18 Q21 4 21 7 V15 Q21 18 18 18 H10 L5 21 V18 Q3 17 3 15 V7 Q3 4 6 4 Z M8 9 H16 M8 13 H13"),
    Agent("Agent 任务", "M4 5 H20 V19 H4 Z M8 9 L11 12 L8 15 M13 15 H17"),
    Character("角色外观", "M8 3 Q12 9 16 3 L22 7 L19 12 L17 11 V21 H7 V11 L5 12 L2 7 Z M7 16 H17"),
    Community("社区工具", "M4 6 H20 V17 H11 L6 21 V17 H4 Z M8 10 H16 M8 13 H14"),
    Social("社交", "M4 7 H20 V18 H4 Z M7 4 H17 M8 11 H16 M8 15 H13"),
    Memory("记忆", "M12 6 Q8 3 3 5 V19 Q8 17 12 20 Q16 17 21 19 V5 Q16 3 12 6 V20 M6 9 L9 10 M15 10 L18 9"),
    Models("模型", "M3 7 L12 2 L21 7 L12 12 Z M3 12 L12 17 L21 12 M3 17 L12 22 L21 17"),
    Market("云端市场", "M4 10 V20 H20 V10 M3 7 L5 3 H19 L21 7 V8 A3 3 0 0 1 15 8 A3 3 0 0 1 9 8 A3 3 0 0 1 3 8 Z M9 20 V14 H15 V20"),
    Plugins("插件", "M5 5 H10 V4 A2.5 2.5 0 0 1 15 4 V5 H20 V10 H19 A2.5 2.5 0 0 0 19 15 H20 V20 H15 V19 A2.5 2.5 0 0 0 10 19 V20 H5 V15 H4 A2.5 2.5 0 0 1 4 10 H5 Z"),
    Linux("Linux", "M4 5 H20 V16 H4 Z M8 20 H16 M12 16 V20 M7 9 L10 11 L7 13 M12 13 H16"),
    Channels("渠道"), Backup("备份"),
    Settings("设置", "M3 7 H7 M13 7 H21 M7 7 A3 3 0 1 0 13 7 A3 3 0 1 0 7 7 M3 17 H11 M17 17 H21 M11 17 A3 3 0 1 0 17 17 A3 3 0 1 0 11 17"),
    Sessions("会话与人格"), Personas("会话与人格"), Preferences("对话与工具权限"), Appearance("外观与壁纸"),
    Performance("性能与内存"), Connections("API 连接"), Privacy("后台运行与隐私"), About("关于");

    val primary: AppPage get() = when (this) {
        Sessions, Personas -> Chat
        Social -> Social
        Connections -> Models
        Performance, Preferences, Appearance, Privacy, Channels, Backup, About -> Settings
        else -> this
    }
}

@Composable
private fun AppPages(home: HomeRuntime, status: CoreStatus.Ready, linux: () -> LinuxWorkspace) {
    val path = home.path
    var page by rememberSaveable { mutableStateOf(AppPage.Chat) }
    var modelEntry by rememberSaveable { mutableStateOf("library") }
    var dataRestored by rememberSaveable { mutableStateOf(false) }
    val settingsScroll = rememberScrollState()
    val messages = key(home.thread?.sessionId) { rememberLazyListState() }
    val focus = LocalFocusManager.current
    fun open(next: AppPage) {
        focus.clearFocus()
        if (next == AppPage.Models) modelEntry = "library"
        page = next
    }
    fun back() = open(if (page.primary == page) AppPage.Chat else page.primary)
    BackHandler(page != AppPage.Chat) { back() }
    SidebarLayout(page.primary, ::open) {
        when (page) {
            AppPage.Chat, AppPage.Memory, AppPage.Sessions, AppPage.Personas -> ChatHome(
                home, page, messages, ::open, dataRestored, { dataRestored = false }
            ) { purpose ->
                open(AppPage.Models)
                modelEntry = purpose
            }
            AppPage.Social -> if (BuildConfig.TOWN_PREVIEW) SocialPage() else {
                Column(Modifier.fillMaxSize().padding(16.dp)) {
                    ChatCard {
                        Text("AI 小镇", style = MaterialTheme.typography.titleLarge)
                        Text("AI 小镇正在开发中，暂未开放。")
                    }
                }
            }
            AppPage.Community -> CommunityPage(home, ::open)
            AppPage.Models -> ModelCenter(path, modelEntry) { open(AppPage.Connections) }
            AppPage.Connections -> Connections(path, ::back)
            AppPage.Settings -> SettingsMenu(settingsScroll, ::open, ::back)
            AppPage.Preferences -> ConversationSettings(path, ::back)
            AppPage.Performance -> PerformanceSettings(::back)
            AppPage.Appearance -> AppearanceSettings(::back)
            AppPage.Agent -> AgentPage(home, ::open)
            AppPage.Character -> CharacterPage(home)
            AppPage.Market -> CloudMarketPage(path, ::open)
            AppPage.Plugins -> PluginPage(path, ::back)
            AppPage.Linux -> LinuxEnvironmentPage(linux(), home.visible)
            AppPage.Channels -> ChannelPage(home, ::back)
            AppPage.Privacy -> PrivacySettings(home, ::back)
            AppPage.Backup -> BackupPage(path, ::back) { dataRestored = true; home.dataChanged() }
            AppPage.About -> Column(Modifier.fillMaxSize()) {
                Row(Modifier.padding(start = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                    SidebarButton()
                    TextButton(onClick = ::back) { Text("返回设置") }
                }
                Home(status, home::start)
            }
        }
    }
    if (home.visible) ApprovalDialog(path, home.channelRunning)
}

private enum class SidebarMode { Expanded, Icons, Hidden }

// The button lives in the existing page header, never over a title or back button.
private val LocalOpenSidebar = compositionLocalOf<(() -> Unit)?> { null }
private const val MenuIcon = "M3 6 H21 M3 12 H21 M3 18 H21"
private const val CollapseIcon = "M5 3 H19 Q21 3 21 5 V19 Q21 21 19 21 H5 Q3 21 3 19 V5 Q3 3 5 3 Z M9 3 V21 M16 9 L13 12 L16 15"
private const val HideIcon = "M4 4 V20 M12 6 L6 12 L12 18 M7 12 H21"

@Composable
internal fun SidebarButton() {
    val expand = LocalOpenSidebar.current ?: return
    SidebarAction(MenuIcon, "展开侧边栏", expand)
}

@Composable
private fun SidebarLayout(selected: AppPage, open: (AppPage) -> Unit, content: @Composable () -> Unit) {
    val context = LocalContext.current
    val prefs = remember(context) { context.getSharedPreferences("mobile_runtime", Context.MODE_PRIVATE) }
    val focus = LocalFocusManager.current
    var choice by rememberSaveable {
        val saved = prefs.getString("sidebar_mode", null)
        mutableStateOf(SidebarMode.entries.firstOrNull { it.name == saved })
    }
    BoxWithConstraints(Modifier.fillMaxSize().background(Mist).safeDrawingPadding()) {
        val wide = maxWidth >= 700.dp
        // Expanding a narrow screen is temporary. Keep its dock and page width unchanged.
        var drawerOpen by rememberSaveable(wide) { mutableStateOf(false) }
        val overlay = !wide && drawerOpen
        val dock = if (wide) choice ?: SidebarMode.Expanded
            else if (choice == SidebarMode.Hidden) SidebarMode.Hidden else SidebarMode.Icons
        fun dismiss() { drawerOpen = false }
        fun change(next: SidebarMode) {
            if (next == SidebarMode.Expanded && !wide) {
                focus.clearFocus()
                drawerOpen = true
            } else {
                dismiss()
                choice = next
                prefs.edit().putString("sidebar_mode", next.name).apply()
            }
        }
        val expand = { change(SidebarMode.Expanded) }
        Row(Modifier.fillMaxSize().then(if (overlay) Modifier.clearAndSetSemantics {} else Modifier)) {
            if (dock != SidebarMode.Hidden) {
                AppSidebar(selected, dock == SidebarMode.Expanded, ::change, open)
            }
            Box(Modifier.weight(1f).fillMaxHeight()) {
                CompositionLocalProvider(LocalOpenSidebar provides (if (dock == SidebarMode.Hidden) expand else null)) {
                    content()
                }
            }
        }
        AnimatedVisibility(visible = overlay, enter = fadeIn(), exit = fadeOut()) {
            Box(Modifier.fillMaxSize().background(Ink.copy(alpha = 0.32f))
                .clickable(interactionSource = remember { MutableInteractionSource() }, indication = null,
                    onClickLabel = "收起侧边栏", onClick = ::dismiss))
        }
        val drawerWidth = (maxWidth - 48.dp).coerceIn(0.dp, 224.dp)
        AnimatedVisibility(visible = overlay, enter = slideInHorizontally { -it }, exit = slideOutHorizontally { -it }) {
            Box(Modifier.width(drawerWidth).semantics { paneTitle = "主导航" }) {
                AppSidebar(selected, true, ::change) { destination ->
                    dismiss()
                    open(destination)
                }
            }
        }
        // Register after page handlers: back dismisses the drawer before it navigates.
        BackHandler(enabled = overlay, onBack = ::dismiss)
    }
}

@Composable
private fun SidebarIcon(icon: String, tint: Color, active: Boolean = false) {
    val path = remember(icon) { PathParser().parsePathString(icon).toPath() }
    Canvas(Modifier.size(22.dp)) {
        scale(size.width / 24f, pivot = Offset.Zero) {
            drawPath(path, tint, style = Stroke(width = if (active) 2.1f else 1.75f,
                cap = StrokeCap.Round, join = StrokeJoin.Round))
        }
    }
}

@Composable
private fun SidebarAction(icon: String, label: String, onClick: () -> Unit) {
    IconButton(onClick = onClick, modifier = Modifier.size(48.dp).semantics { contentDescription = label }) {
        SidebarIcon(icon, Teal)
    }
}

@Composable
private fun AppSidebar(selected: AppPage, expanded: Boolean, change: (SidebarMode) -> Unit, open: (AppPage) -> Unit) {
    Surface(Modifier.width(if (expanded) 224.dp else 60.dp).fillMaxHeight(), color = Color.White) {
        Column(Modifier.fillMaxSize().padding(horizontal = if (expanded) 12.dp else 6.dp, vertical = 4.dp),
            horizontalAlignment = Alignment.CenterHorizontally) {
            if (expanded) {
                Row(Modifier.fillMaxWidth().height(60.dp), verticalAlignment = Alignment.CenterVertically) {
                    Image(painterResource(R.drawable.orca), null, Modifier.size(34.dp))
                    Text("大肥鱼之家", Modifier.weight(1f).padding(start = 8.dp), fontWeight = FontWeight.Bold,
                        style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    SidebarAction(CollapseIcon, "收起为仅图标") { change(SidebarMode.Icons) }
                }
            } else SidebarAction(MenuIcon, "展开侧边栏") { change(SidebarMode.Expanded) }
            Column(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()).padding(vertical = 6.dp),
                verticalArrangement = Arrangement.spacedBy(3.dp)) {
                AppPage.entries.filter { it.icon.isNotEmpty() }.forEach { dest ->
                    val active = selected == dest
                    val tint = if (active) Teal else Color(0xFF536E80)
                    if (dest == AppPage.Settings) HorizontalDivider(Modifier.padding(horizontal = 8.dp, vertical = 5.dp))
                    Surface(selected = active, onClick = { open(dest) },
                        modifier = Modifier.fillMaxWidth().semantics { if (!expanded) contentDescription = dest.title },
                        shape = RoundedCornerShape(14.dp), color = if (active) palette.primaryContainer else Color.Transparent) {
                        Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(horizontal = if (expanded) 14.dp else 0.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = if (expanded) Arrangement.spacedBy(14.dp) else Arrangement.Center) {
                            SidebarIcon(dest.icon, tint, active)
                            if (expanded) Text(dest.title, color = tint, maxLines = 1, style = MaterialTheme.typography.bodyLarge,
                                fontWeight = if (active) FontWeight.Bold else FontWeight.Medium)
                        }
                    }
                }
            }
            HorizontalDivider(Modifier.padding(horizontal = 6.dp))
            if (expanded) {
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceEvenly) {
                    TextButton(onClick = { change(SidebarMode.Icons) }) { Text("仅图标") }
                    TextButton(onClick = { change(SidebarMode.Hidden) }) { Text("全部隐藏") }
                }
            } else SidebarAction(HideIcon, "全部隐藏侧边栏") { change(SidebarMode.Hidden) }
        }
    }
}

@Composable
private fun Home(status: CoreStatus, retry: () -> Unit) {
    val compact = LocalConfiguration.current.screenHeightDp < 520
    Column(Modifier.fillMaxSize().background(Mist).safeDrawingPadding().verticalScroll(rememberScrollState())
        .padding(horizontal = 18.dp, vertical = if (compact) 8.dp else 22.dp),
        horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.Center) {
        if (!compact) {
            Image(painterResource(R.drawable.orca), null, Modifier.size(98.dp))
            Spacer(Modifier.height(12.dp))
            Text(stringResource(R.string.welcome), color = Teal, letterSpacing = 4.sp)
        }
        Text(stringResource(R.string.app_name), textAlign = TextAlign.Center, fontWeight = FontWeight.Bold,
            style = if (compact) MaterialTheme.typography.titleLarge else MaterialTheme.typography.headlineMedium)
        Spacer(Modifier.height(if (compact) 8.dp else 22.dp))
        Surface(Modifier.widthIn(max = 420.dp).fillMaxWidth().semantics { liveRegion = LiveRegionMode.Polite },
            shape = RoundedCornerShape(24.dp), color = Color.White) {
            Column(Modifier.padding(18.dp), horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(12.dp)) {
                when (status) {
                    CoreStatus.Loading -> {
                        CircularProgressIndicator(Modifier.size(24.dp), strokeWidth = 2.dp)
                        Text(stringResource(R.string.status_loading))
                    }
                    CoreStatus.Failed -> {
                        Text(stringResource(R.string.status_failed), color = MaterialTheme.colorScheme.error)
                        Text(stringResource(R.string.hint), textAlign = TextAlign.Center)
                        Button(onClick = retry) { Text(stringResource(R.string.retry)) }
                    }
                    is CoreStatus.StorageFailed -> {
                        Text(stringResource(if (status.needsUpgrade) R.string.storage_upgrade else R.string.storage_error),
                            color = MaterialTheme.colorScheme.error, textAlign = TextAlign.Center)
                        Button(onClick = retry) { Text(stringResource(R.string.retry)) }
                    }
                    is CoreStatus.Ready -> {
                        Text(stringResource(R.string.status_ready), color = Teal, fontWeight = FontWeight.Bold)
                        Text(stringResource(R.string.version_label))
                        Text(status.version, style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.Bold)
                        HorizontalDivider()
                        status.storage?.let { storage ->
                            Text(stringResource(R.string.storage_ready, storage.schema.toInt()), color = Teal)
                            val created = java.time.Instant.ofEpochSecond(storage.createdAt).atZone(java.time.ZoneId.systemDefault())
                                .format(java.time.format.DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm:ss"))
                            Text(stringResource(R.string.storage_date, created), style = MaterialTheme.typography.bodySmall, color = chatMuted)
                        }
                    }
                }
            }
        }
    }
}
