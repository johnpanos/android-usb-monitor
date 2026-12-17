package dev.monitor.app

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.*
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringArrayResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp

/** Nine dots to connect, by drawing or by tapping one after another. Sends the pattern as soon as it is long enough. */
@Composable
fun PatternPad(modifier: Modifier = Modifier) {
    val dots = remember { mutableStateListOf<Int>() }
    var finger by remember { mutableStateOf<Offset?>(null) }
    val haptic = LocalHapticFeedback.current
    val colors = MaterialTheme.colorScheme
    val open = PcLink.pairing == Pairing.DRAW
    LaunchedEffect(open) { if (open) dots.clear() }

    fun add(d: Int) {
        if (PcLink.pairing != Pairing.DRAW || d in dots || dots.size == PATTERN_DOTS) return
        dots += d; haptic.performHapticFeedback(HapticFeedbackType.SegmentTick)
        if (dots.size == PATTERN_DOTS) { finger = null; PcLink.draw(ByteArray(PATTERN_DOTS) { dots[it].toByte() }) }
    }

    Surface(modifier.aspectRatio(1f), MaterialTheme.shapes.extraLarge, colors.surfaceContainerHigh) {
        Box(Modifier.pointerInput(Unit) {
            val cell = size.width / 3f
            fun center(d: Int) = Offset((d % 3 + .5f) * cell, (d / 3 + .5f) * cell)
            awaitEachGesture {
                var last = awaitFirstDown().also { it.consume() }.position
                var added = 0
                fun visit(to: Offset) {
                    // Fast strokes skip over dots between two events, so look along the line
                    val steps = ((to - last).getDistance() / (cell / 8)).toInt() + 1
                    for (i in 1..steps) {
                        val at = last + (to - last) * (i / steps.toFloat())
                        for (d in 0..8) if ((at - center(d)).getDistance() < cell * .3f && d !in dots) { add(d); added++ }
                    }
                    last = to
                }
                visit(last)
                while (true) {
                    val c = awaitPointerEvent().changes.first(); c.consume()
                    if (!c.pressed) break
                    if (dots.size < PATTERN_DOTS) finger = c.position
                    for (h in c.historical) visit(h.position)   // several moves can arrive as one, and corners matter
                    visit(c.position)
                }
                finger = null
                if (added > 1 && dots.size < PATTERN_DOTS) dots.clear()   // a stroke that was too short: start over
            }
        }) {
            Canvas(Modifier.fillMaxSize()) {
                val cell = size.width / 3f
                fun center(d: Int) = Offset((d % 3 + .5f) * cell, (d / 3 + .5f) * cell)
                val line = dots.map(::center) + listOfNotNull(finger.takeIf { dots.isNotEmpty() })
                for (i in 1 until line.size) drawLine(colors.primary, line[i - 1], line[i], 8.dp.toPx(), StrokeCap.Round)
                for (d in 0..8) drawCircle(if (d in dots) colors.primary else colors.onSurfaceVariant, (if (d in dots) 14.dp else 8.dp).toPx(), center(d))
            }
            // Invisible buttons for screen readers
            val places = stringArrayResource(R.array.dots)
            Column { for (y in 0..2) Row(Modifier.weight(1f)) { for (x in 0..2) { val d = y * 3 + x
                Box(Modifier.weight(1f).fillMaxHeight().semantics { role = Role.Button; contentDescription = places[d]; selected = d in dots; onClick { add(d); true } })
            } } }
        }
    }
}
