package my.rfhn.app.terralink.core

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.BatteryManager

/**
 * Forwards this device's battery level and charging state to the core, only when they
 * change (ACTION_BATTERY_CHANGED fires often for voltage/temperature updates).
 */
class BatteryMonitor(private val context: Context, private val onChange: (UByte, Boolean) -> Unit) {
    private var last: Pair<Int, Boolean>? = null

    private val receiver = object : BroadcastReceiver() {
        override fun onReceive(c: Context, intent: Intent) = handle(intent)
    }

    fun start() {
        // Sticky broadcast: registering delivers the current state immediately.
        context.registerReceiver(receiver, IntentFilter(Intent.ACTION_BATTERY_CHANGED))?.let(::handle)
    }

    fun stop() {
        runCatching { context.unregisterReceiver(receiver) }
        last = null
    }

    private fun handle(intent: Intent) {
        val level = intent.getIntExtra(BatteryManager.EXTRA_LEVEL, -1)
        val scale = intent.getIntExtra(BatteryManager.EXTRA_SCALE, -1)
        val present = intent.getBooleanExtra(BatteryManager.EXTRA_PRESENT, true)
        val status = intent.getIntExtra(BatteryManager.EXTRA_STATUS, -1)
        val pct = if (present && level >= 0 && scale > 0) (level * 100 / scale).coerceIn(0, 100) else 255
        val charging = pct != 255 &&
            (status == BatteryManager.BATTERY_STATUS_CHARGING || status == BatteryManager.BATTERY_STATUS_FULL)
        val now = pct to charging
        if (now == last) return
        last = now
        onChange(pct.toUByte(), charging)
    }
}
