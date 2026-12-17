package dev.monitor.app

import android.content.Context
import android.content.SharedPreferences
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.edit
import kotlin.reflect.KProperty

/** Settings kept on the device, readable as Compose state. */
class Prefs(context: Context) {
    private val store = context.getSharedPreferences("settings", Context.MODE_PRIVATE)

    var autoSize by Bool("autoSize", true)
    var sizePercent by Num("sizePercent", 200)
    var touch by Bool("touch", true)
    var tearFree by Bool("tearFree", true)
    var keepOn by Bool("keepOn", true)
    var introSeen by Bool("introSeen", false)

    private abstract inner class Pref<T>(first: T) {
        private var value by mutableStateOf(first)
        operator fun getValue(o: Any?, p: KProperty<*>) = value
        operator fun setValue(o: Any?, p: KProperty<*>, v: T) { value = v; store.edit { save(v) } }
        abstract fun SharedPreferences.Editor.save(v: T)
    }
    private inner class Bool(val key: String, default: Boolean) : Pref<Boolean>(store.getBoolean(key, default)) {
        override fun SharedPreferences.Editor.save(v: Boolean) { putBoolean(key, v) }
    }
    private inner class Num(val key: String, default: Int) : Pref<Int>(store.getInt(key, default)) {
        override fun SharedPreferences.Editor.save(v: Int) { putInt(key, v) }
    }
}
