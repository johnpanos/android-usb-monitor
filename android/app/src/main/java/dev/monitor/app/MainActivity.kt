package dev.monitor.app

import android.annotation.SuppressLint
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.res.Configuration
import android.database.ContentObserver
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.view.InputDevice
import android.view.MotionEvent
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.view.WindowManager
import android.widget.FrameLayout
import androidx.activity.ComponentActivity
import androidx.activity.enableEdgeToEdge
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.ComposeView
import kotlin.math.PI
import kotlin.math.atan
import kotlin.math.cos
import kotlin.math.roundToInt
import kotlin.math.sin
import kotlin.math.tan

/** Desktop widgets read well at about this density per 1x of GNOME scale. The PC uses the same figure. */
private const val DPI_PER_SCALE = 180f

/** What the device itself can tell about the route to the PC. */
data class Checks(val cable: Boolean, val developer: Boolean, val debugging: Boolean)

/** Shows the PC's monitor. The surface size (fold state, rotation, window) decides the monitor's resolution. */
class MainActivity : ComponentActivity(), SurfaceHolder.Callback {
    private lateinit var prefs: Prefs
    private var checks by mutableStateOf(Checks(cable = false, developer = false, debugging = false))
    private var paused by mutableStateOf(false)
    private var density by mutableIntStateOf(0)
    private var hz = 60

    private val usb = object : BroadcastReceiver() { override fun onReceive(c: Context, i: Intent) = check(i) }
    private val settings = object : ContentObserver(Handler(Looper.getMainLooper())) { override fun onChange(self: Boolean) = check() }

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        prefs = Prefs(this)
        PcLink.start(this, deviceName())
        density = resources.configuration.densityDpi
        val picture = SurfaceView(this).apply { holder.addCallback(this@MainActivity); setOnTouchListener(::onTouch); setOnHoverListener { v, e -> if (isPen(e, 0)) pen(v, e, 0); true } }
        val ui = ComposeView(this)
        setContentView(FrameLayout(this).apply { addView(picture); addView(ui) })
        ui.setContent {
            MonitorTheme {
                App(prefs, checks, paused, autoPercent = autoPercent(),
                    onPause = { if (it) Native.leave(); paused = it },
                    // With nothing to show the whole layer goes away: touches reach the picture, and nothing is blended over it
                    onCovering = { covering -> ui.visibility = if (covering) View.VISIBLE else View.GONE; fullscreen(!covering) })
            }
            val dpi = if (prefs.autoSize) density else (prefs.sizePercent / 100f * DPI_PER_SCALE).roundToInt()
            LaunchedEffect(dpi, paused, prefs.tearFree) { Native.configure(dpi, paused, hasPen(), prefs.tearFree) }
        }
        contentResolver.registerContentObserver(Settings.Global.CONTENT_URI, true, settings)
    }

    private fun autoPercent() = ((density / DPI_PER_SCALE * 4).roundToInt().coerceAtLeast(4)) * 25
    private fun deviceName() = Settings.Global.getString(contentResolver, Settings.Global.DEVICE_NAME) ?: Build.MODEL

    override fun onStart() { super.onStart(); check(registerReceiver(usb, IntentFilter("android.hardware.usb.action.USB_STATE"), RECEIVER_EXPORTED)) }
    override fun onStop() { unregisterReceiver(usb); super.onStop() }
    override fun onDestroy() { contentResolver.unregisterContentObserver(settings); super.onDestroy() }
    override fun onConfigurationChanged(newConfig: Configuration) { super.onConfigurationChanged(newConfig); density = newConfig.densityDpi }

    private fun check(usbState: Intent? = null) {
        fun on(key: String) = Settings.Global.getInt(contentResolver, key, 0) != 0
        checks = Checks(usbState?.getBooleanExtra("connected", false) ?: checks.cable,
            on(Settings.Global.DEVELOPMENT_SETTINGS_ENABLED), on(Settings.Global.ADB_ENABLED))
    }

    private var isFullscreen = false
    private fun fullscreen(on: Boolean) {
        isFullscreen = on
        window.insetsController?.run {
            systemBarsBehavior = WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            if (on) hide(WindowInsets.Type.systemBars()) else show(WindowInsets.Type.systemBars())
        }
        if (on && prefs.keepOn) window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        else window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
    }
    override fun onWindowFocusChanged(focus: Boolean) { super.onWindowFocusChanged(focus); if (focus) fullscreen(isFullscreen) }

    override fun surfaceCreated(h: SurfaceHolder) {}
    override fun surfaceChanged(h: SurfaceHolder, format: Int, w: Int, height: Int) {
        // Ask for the panel's fastest mode: inner and cover screens can differ
        hz = display.supportedModes.maxOf { it.refreshRate }.roundToInt()
        h.surface.setFrameRate(hz.toFloat(), Surface.FRAME_RATE_COMPATIBILITY_DEFAULT)
        Native.setSurface(h.surface, w, height, hz)
    }
    override fun surfaceDestroyed(h: SurfaceHolder) = Native.setSurface(null, 0, 0, 0)

    private fun hasPen() = InputDevice.getDeviceIds().any { InputDevice.getDevice(it)?.supportsSource(InputDevice.SOURCE_STYLUS) == true }
    private fun isPen(e: MotionEvent, i: Int) = e.getToolType(i) == MotionEvent.TOOL_TYPE_STYLUS || e.getToolType(i) == MotionEvent.TOOL_TYPE_ERASER

    private fun pen(v: View, e: MotionEvent, i: Int) {
        val away = e.actionMasked == MotionEvent.ACTION_HOVER_EXIT || e.actionMasked == MotionEvent.ACTION_CANCEL
        val down = when (e.actionMasked) { MotionEvent.ACTION_DOWN, MotionEvent.ACTION_MOVE, MotionEvent.ACTION_POINTER_DOWN -> true; else -> false }
        var flags = if (away) 0 else 1
        if (down) flags = flags or 2
        if (e.buttonState and (MotionEvent.BUTTON_STYLUS_PRIMARY or MotionEvent.BUTTON_SECONDARY) != 0) flags = flags or 4
        if (e.buttonState and (MotionEvent.BUTTON_STYLUS_SECONDARY or MotionEvent.BUTTON_TERTIARY) != 0) flags = flags or 8
        if (e.getToolType(i) == MotionEvent.TOOL_TYPE_ERASER) flags = flags or 16
        fun send(x: Float, y: Float, pressure: Float, tilt: Float, direction: Float) {
            // Android gives the angle from upright and the direction the tip points. PCs want how far the top end leans right and towards you.
            val lean = tan(tilt.coerceIn(0f, 1.55f))
            fun degrees(r: Float) = r * 180f / PI.toFloat()
            Native.pen(flags, x / v.width, y / v.height, pressure, degrees(atan(-sin(direction) * lean)), degrees(atan(cos(direction) * lean)))
        }
        // Positions between two events matter for smooth ink
        for (h in 0 until e.historySize) send(e.getHistoricalX(i, h), e.getHistoricalY(i, h), e.getHistoricalPressure(i, h),
            e.getHistoricalAxisValue(MotionEvent.AXIS_TILT, i, h), e.getHistoricalOrientation(i, h))
        send(e.getX(i), e.getY(i), e.getPressure(i), e.getAxisValue(MotionEvent.AXIS_TILT, i), e.getOrientation(i))
    }

    @SuppressLint("ClickableViewAccessibility") // every touch belongs to the PC
    private fun onTouch(v: View, e: MotionEvent): Boolean {
        val i = e.actionIndex
        // The pen always arrives as a pointer of its own
        if (isPen(e, i)) { if (e.actionMasked == MotionEvent.ACTION_DOWN) v.requestUnbufferedDispatch(e); pen(v, e, i); return true }
        if (!prefs.touch) return true
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> {
                if (e.actionMasked == MotionEvent.ACTION_DOWN) v.requestUnbufferedDispatch(e) // moves right away, not once per frame
                Native.touch(0, e.getPointerId(i), e.getX(i), e.getY(i))
            }
            MotionEvent.ACTION_MOVE -> for (p in 0 until e.pointerCount) Native.touch(1, e.getPointerId(p), e.getX(p), e.getY(p))
            MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP -> Native.touch(2, e.getPointerId(i), 0f, 0f)
            MotionEvent.ACTION_CANCEL -> for (p in 0 until e.pointerCount) Native.touch(2, e.getPointerId(p), 0f, 0f)
        }
        return true
    }
}
