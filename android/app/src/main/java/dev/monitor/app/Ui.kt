package dev.monitor.app

import android.content.ActivityNotFoundException
import android.content.Intent
import android.provider.Settings
import androidx.activity.compose.BackHandler
import androidx.annotation.DrawableRes
import androidx.annotation.StringRes
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlin.math.roundToInt

@Composable
fun MonitorTheme(content: @Composable () -> Unit) {
    val c = LocalContext.current
    MaterialTheme(if (isSystemInDarkTheme()) dynamicDarkColorScheme(c) else dynamicLightColorScheme(c), content = content)
}

/** Everything drawn over, or instead of, the picture. [onCovering] reports whether anything is. */
@Composable
fun App(prefs: Prefs, checks: Checks, paused: Boolean, autoPercent: Int, onPause: (Boolean) -> Unit, onCovering: (Boolean) -> Unit) {
    var settings by rememberSaveable { mutableStateOf(false) }
    var controls by rememberSaveable { mutableStateOf(false) }
    var hadPicture by rememberSaveable { mutableStateOf(false) }
    val link = Native.link
    val live = link == Link.PICTURE && !paused

    // A brief drop keeps the last picture instead of flashing a message
    var desktop by remember { mutableStateOf(false) }
    LaunchedEffect(live, paused) {
        if (live) hadPicture = true else if (desktop && !paused) delay(800)
        desktop = live
        if (!live) controls = false
    }
    val showDesktop = desktop && prefs.introSeen && !settings
    LaunchedEffect(showDesktop, controls, prefs.keepOn) { onCovering(!showDesktop || controls) }

    BackHandler(showDesktop) { controls = true }
    BackHandler(settings) { settings = false }

    when {
        showDesktop -> if (controls) ControlsSheet(prefs, autoPercent, onDisconnect = { controls = false; hadPicture = false; onPause(true) }) { controls = false }
        settings -> SettingsScreen(prefs, autoPercent) { settings = false }
        else -> StatusScreen(status(link, PcLink.pairing, checks, paused, hadPicture, desktop), checks, link, onSettings = { settings = true },
            onConnect = { onPause(false) }, onReady = { prefs.introSeen = true })
    }
}

enum class Status(@StringRes val title: Int, @StringRes val body: Int, @DrawableRes val icon: Int, @StringRes val action: Int? = null, val steps: Boolean = true) {
    CABLE(R.string.cable_title, R.string.cable_body, R.drawable.ic_usb),
    DEVELOPER(R.string.devopts_title, R.string.devopts_body, R.drawable.ic_developer_mode, R.string.devopts_action),
    DEBUGGING(R.string.debug_title, R.string.debug_body, R.drawable.ic_developer_mode, R.string.debug_action),
    PC(R.string.pc_title, R.string.pc_body, R.drawable.ic_desktop_windows, R.string.pc_action),
    PAIR_OPENING(R.string.pair_title, R.string.pair_opening, R.drawable.ic_desktop_windows, steps = false),
    PAIR(R.string.pair_title, R.string.pair_body, R.drawable.ic_desktop_windows, R.string.cancel, steps = false),
    PAIR_AGAIN(R.string.pair_again_title, R.string.pair_again_body, R.drawable.ic_desktop_windows, R.string.cancel, steps = false),
    PAIR_CANCELLED(R.string.pair_cancelled_title, R.string.pair_cancelled_body, R.drawable.ic_desktop_windows, R.string.pair_action, steps = false),
    STARTING(R.string.starting_title, R.string.starting_body, R.drawable.ic_desktop_windows),
    UNPLUGGED(R.string.unplugged_title, R.string.unplugged_body, R.drawable.ic_usb, steps = false),
    LOST(R.string.lost_title, R.string.lost_body, R.drawable.ic_desktop_windows, steps = false),
    PAUSED(R.string.paused_title, R.string.paused_body, R.drawable.ic_link_off, R.string.paused_action, steps = false),
    READY(R.string.ready_title, R.string.ready_body, R.drawable.ic_check_circle, R.string.ready_action, steps = false),
}

fun status(link: Link, pairing: Pairing, c: Checks, paused: Boolean, hadPicture: Boolean, desktop: Boolean) = when {
    paused -> Status.PAUSED
    desktop -> Status.READY
    pairing == Pairing.CANCELLED -> Status.PAIR_CANCELLED
    pairing == Pairing.DRAW || pairing == Pairing.CHECKING -> if (PcLink.wrong) Status.PAIR_AGAIN else Status.PAIR
    pairing != Pairing.NONE -> Status.PAIR_OPENING
    link != Link.NONE -> Status.STARTING
    hadPicture -> if (c.cable) Status.LOST else Status.UNPLUGGED
    !c.cable -> Status.CABLE
    !c.developer && !c.debugging -> Status.DEVELOPER
    !c.debugging -> Status.DEBUGGING
    else -> Status.PC
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun StatusScreen(status: Status, checks: Checks, link: Link, onSettings: () -> Unit, onConnect: () -> Unit, onReady: () -> Unit) {
    val context = LocalContext.current
    val uri = LocalUriHandler.current
    val help = stringResource(R.string.help_url)
    fun open(action: String) = try { context.startActivity(Intent(action)) } catch (_: ActivityNotFoundException) { context.startActivity(Intent(Settings.ACTION_SETTINGS)) }
    val act = {
        when (status) {
            Status.DEVELOPER -> open(Settings.ACTION_DEVICE_INFO_SETTINGS)
            Status.DEBUGGING -> open(Settings.ACTION_APPLICATION_DEVELOPMENT_SETTINGS)
            Status.PC -> uri.openUri(help)
            Status.PAUSED -> onConnect()
            Status.PAIR_CANCELLED -> PcLink.begin()
            Status.PAIR, Status.PAIR_AGAIN -> PcLink.cancel()
            Status.READY -> onReady()
            else -> {}
        }
    }
    // Ask for the pattern only once someone is looking at this screen
    LaunchedEffect(PcLink.pairing) { if (PcLink.pairing == Pairing.NEEDED) PcLink.begin() }
    val drawing = status == Status.PAIR || status == Status.PAIR_AGAIN
    Scaffold(topBar = {
        TopAppBar(title = { Text(stringResource(R.string.app_name)) }, actions = {
            IconButton(onSettings) { Icon(painterResource(R.drawable.ic_settings), stringResource(R.string.settings)) }
        })
    }) { inset ->
        BoxWithConstraints(Modifier.fillMaxSize().padding(inset).consumeWindowInsets(inset)) {
            if (maxWidth >= 600.dp) Row(Modifier.fillMaxSize().padding(start = 24.dp, end = 24.dp, bottom = 24.dp), Arrangement.spacedBy(24.dp)) {
                if (drawing) Box(Modifier.weight(1f).fillMaxHeight(), Alignment.Center) { PatternPad(Modifier.widthIn(max = 480.dp)) }
                else Illustration(status, Modifier.weight(1f).fillMaxHeight())
                // Centred while it fits, scrollable when it does not
                Box(Modifier.weight(1f).fillMaxHeight(), Alignment.CenterStart) {
                    Column(Modifier.widthIn(max = 480.dp).verticalScroll(rememberScrollState())) { Details(status, checks, link, act) }
                }
            } else if (drawing) Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(start = 16.dp, end = 16.dp, bottom = 24.dp)) {
                Details(status, checks, link, act = null)
                PatternPad(Modifier.padding(vertical = 24.dp).widthIn(max = 360.dp).align(Alignment.CenterHorizontally))
                TextButton(act) { Text(stringResource(R.string.cancel)) }
            } else Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(start = 16.dp, end = 16.dp, bottom = 24.dp)) {
                Illustration(status, Modifier.fillMaxWidth().height(200.dp))
                Spacer(Modifier.height(24.dp))
                Details(status, checks, link, act)
            }
        }
    }
}

@Composable
private fun Illustration(status: Status, modifier: Modifier) {
    Surface(modifier, MaterialTheme.shapes.extraLarge, MaterialTheme.colorScheme.secondaryContainer) {
        Box(contentAlignment = Alignment.Center) { Icon(painterResource(status.icon), null, Modifier.size(96.dp)) }
    }
}

@Composable
private fun Details(status: Status, checks: Checks, link: Link, act: (() -> Unit)?) {
    var slow by remember(status) { mutableStateOf(false) }
    if (status == Status.STARTING) LaunchedEffect(Unit) { delay(8000); slow = true }
    Column(Modifier.semantics { liveRegion = LiveRegionMode.Polite }) {
        Text(stringResource(status.title), Modifier.semantics { heading() }, style = MaterialTheme.typography.headlineMedium)
        Spacer(Modifier.height(8.dp))
        Text(stringResource(if (slow) R.string.starting_slow else status.body), style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
    if (status == Status.STARTING || status == Status.LOST || status == Status.PAIR_OPENING) { Spacer(Modifier.height(24.dp)); LinearProgressIndicator(Modifier.fillMaxWidth()) }
    if (act != null) status.action?.let {
        Spacer(Modifier.height(24.dp))
        if (it == R.string.cancel) OutlinedButton(act) { Text(stringResource(it)) } else Button(act) { Text(stringResource(it)) }
    }
    if (status.steps) {
        Spacer(Modifier.height(24.dp))
        Card {
            val pc = link != Link.NONE
            Step(R.string.step_cable, checks.cable || pc)
            Step(R.string.step_debug, checks.debugging || pc)
            Step(R.string.step_pc, pc)
        }
    }
}

@Composable
private fun Step(@StringRes label: Int, done: Boolean) {
    val state = stringResource(if (done) R.string.done else R.string.not_done)
    ListItem(colors = ListItemDefaults.colors(containerColor = Color.Transparent), leadingContent = {
        Icon(painterResource(if (done) R.drawable.ic_check_circle else R.drawable.ic_radio_button_unchecked), state,
            tint = if (done) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant)
    }) { Text(stringResource(label)) }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SettingsScreen(prefs: Prefs, autoPercent: Int, onBack: () -> Unit) {
    val context = LocalContext.current
    val uri = LocalUriHandler.current
    val help = stringResource(R.string.help_url)
    val scroll = TopAppBarDefaults.pinnedScrollBehavior()
    Scaffold(topBar = {
        TopAppBar(title = { Text(stringResource(R.string.settings)) }, scrollBehavior = scroll, navigationIcon = {
            IconButton(onBack) { Icon(painterResource(R.drawable.ic_arrow_back), stringResource(R.string.back)) }
        })
    }) { inset ->
        Box(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(inset), Alignment.TopCenter) {
            Column(Modifier.widthIn(max = 640.dp)) {
                SettingsList(prefs, autoPercent)
                HorizontalDivider(Modifier.padding(vertical = 8.dp))
                var asking by rememberSaveable { mutableStateOf(false) }
                var paired by remember { mutableStateOf(PcLink.hasPairedPc()) }
                ListItem({ asking = true }, enabled = paired, supportingContent = { Text(stringResource(if (paired) R.string.forget_body else R.string.forget_none)) }) { Text(stringResource(R.string.forget)) }
                if (asking) AlertDialog({ asking = false }, title = { Text(stringResource(R.string.forget_title)) }, text = { Text(stringResource(R.string.forget_text)) },
                    confirmButton = { TextButton({ PcLink.forgetAll(); paired = false; asking = false }) { Text(stringResource(R.string.forget_action)) } },
                    dismissButton = { TextButton({ asking = false }) { Text(stringResource(R.string.cancel)) } })
                val version = remember { context.packageManager.getPackageInfo(context.packageName, 0).versionName.orEmpty() }
                ListItem({ uri.openUri(help) }, supportingContent = { Text(stringResource(R.string.version, version)) }) { Text(stringResource(R.string.help)) }
            }
        }
    }
}

/** The same settings appear on the settings screen and in the controls sheet. */
@Composable
private fun SettingsList(prefs: Prefs, autoPercent: Int, color: Color = Color.Transparent) {
    Toggle(R.string.auto_size, R.string.auto_size_body, prefs.autoSize, color) { prefs.sizePercent = autoPercent.coerceIn(100, 300); prefs.autoSize = it }
    if (!prefs.autoSize) {
        // The desktop is rearranged on every change, so apply only when the finger lifts
        val size = remember(prefs.sizePercent) { SliderState(prefs.sizePercent.toFloat(), steps = 7, trackRange = 100f..300f) }
        val label = stringResource(R.string.size)
        ListItem(colors = ListItemDefaults.colors(containerColor = color), trailingContent = { Text(stringResource(R.string.percent, size.value.roundToInt())) }, supportingContent = {
            Slider(size, { size.value = it }, Modifier.semantics { contentDescription = label }, onValueChangeFinished = { prefs.sizePercent = size.value.roundToInt() })
        }) { Text(label) }
    }
    Toggle(R.string.touch, R.string.touch_body, prefs.touch, color) { prefs.touch = it }
    Toggle(R.string.tear_free, R.string.tear_free_body, prefs.tearFree, color) { prefs.tearFree = it }
    Toggle(R.string.keep_on, R.string.keep_on_body, prefs.keepOn, color) { prefs.keepOn = it }
}

@Composable
private fun Toggle(@StringRes title: Int, @StringRes body: Int, on: Boolean, color: Color, set: (Boolean) -> Unit) {
    ListItem(Modifier.toggleable(on, role = Role.Switch, onValueChange = set), supportingContent = { Text(stringResource(body)) },
        colors = ListItemDefaults.colors(containerColor = color), trailingContent = { Switch(on, null) }) { Text(stringResource(title)) }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ControlsSheet(prefs: Prefs, autoPercent: Int, onDisconnect: () -> Unit, onDismiss: () -> Unit) {
    // No scrim: the desktop stays visible while its size is being adjusted
    ModalBottomSheet(onDismiss, sheetState = rememberBottomSheetState(SheetValue.Hidden, setOf(SheetValue.Hidden, SheetValue.Expanded)), scrimColor = Color.Transparent) {
        Column(Modifier.verticalScroll(rememberScrollState()).padding(bottom = 16.dp)) {
            Column(Modifier.padding(horizontal = 16.dp)) {
                Text(stringResource(R.string.controls), Modifier.semantics { heading() }, style = MaterialTheme.typography.titleLarge)
                val s = Native.stats
                Text(if (s == null) stringResource(R.string.stat_idle) else stringResource(R.string.stat_line, "%.1f".format(s.delayMs), s.updates),
                    style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            Spacer(Modifier.height(8.dp))
            SettingsList(prefs, autoPercent)
            Spacer(Modifier.height(8.dp))
            OutlinedButton(onDisconnect, Modifier.padding(horizontal = 16.dp)) { Text(stringResource(R.string.disconnect)) }
        }
    }
}
