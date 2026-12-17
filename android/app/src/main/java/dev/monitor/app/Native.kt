package dev.monitor.app

import android.view.Surface
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

enum class Link { NONE, PC, PICTURE }
data class Stats(val delayMs: Float, val updates: Int)

/** The renderer and its connection to the PC. It lives as long as the process, across activities and surfaces. */
object Native {
    init { System.loadLibrary("monitor") }

    var link by mutableStateOf(Link.NONE); private set
    var stats by mutableStateOf<Stats?>(null); private set

    /** Blocks until the renderer has let go of the previous surface. */
    external fun setSurface(surface: Surface?, width: Int, height: Int, hz: Int)
    /** [dpi] decides the desktop scale. While [paused] the PC is told that nothing is showing. */
    external fun configure(dpi: Int, paused: Boolean, pen: Boolean, tearFree: Boolean)
    external fun touch(action: Int, id: Int, x: Float, y: Float)
    /** [flags]: 1 near, 2 touching, 4 and 8 buttons, 16 eraser. Position and pressure are 0 to 1, tilt is in degrees. */
    external fun pen(flags: Int, x: Float, y: Float, pressure: Float, tiltX: Float, tiltY: Float)
    /** Hands over a connection to the PC, and returns when it ends. */
    external fun serve(fd: Int)
    /** Asks the PC to remove the monitor now instead of keeping it for a while. */
    external fun leave()

    // Called from the render thread. Compose state may be written from any thread.
    @JvmStatic fun onLink(state: Int) { link = Link.entries[state]; if (state != 2) stats = null }
    @JvmStatic fun onStats(delayUs: Int, updates: Int) { stats = if (updates > 0) Stats(delayUs / 1000f, updates) else null }
}
