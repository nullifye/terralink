package my.rfhn.app.terralink.service

import android.annotation.SuppressLint
import android.content.Context
import android.os.PowerManager
import android.os.SystemClock

/**
 * Keeps the processor running with the screen off while the service needs it: all the time in
 * Emergency mode and calls, or for a few seconds at a time otherwise (see PowerPolicy). Without it
 * the phone sleeps, the mesh timers stop, and peers drop this device though the service is alive.
 * Android ignores it in deep sleep unless battery optimisation is off for TerraLink.
 */
object KeepAwake {
    /** After a message, a call event or Bluetooth link traffic. */
    const val ACTIVITY_MS = 10_000L
    /** For the periodic check: long enough to beacon a few times and exchange waiting messages. */
    const val CHECK_MS = 15_000L
    /** Busy links call [burst] for every packet; renewing this often is enough. */
    private const val RENEW_MS = 2_000L

    private var hold: PowerManager.WakeLock? = null
    private var burst: PowerManager.WakeLock? = null
    @Volatile private var active = false
    /** Awake all the time, so bursts aren't needed. */
    @Volatile var holding = false
        private set
    @Volatile private var burstUntil = 0L

    @Synchronized
    fun start(ctx: Context) {
        val pm = ctx.getSystemService(Context.POWER_SERVICE) as PowerManager
        hold = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "terralink:mesh").apply { setReferenceCounted(false) }
        burst = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "terralink:burst").apply { setReferenceCounted(false) }
        active = true
    }

    /** No timeout on purpose: held until the mode changes, the call ends or the service stops. */
    @SuppressLint("WakelockTimeout")
    @Synchronized
    fun hold(on: Boolean) {
        if (!active || on == holding) return
        if (on) hold?.acquire() else hold?.release()
        holding = on
        // Finish what is under way before sleeping.
        if (!on) burst()
    }

    fun burst(ms: Long = ACTIVITY_MS) {
        if (!active || holding) return
        val until = SystemClock.elapsedRealtime() + ms
        if (until - burstUntil < RENEW_MS) return
        synchronized(this) {
            if (!active) return
            burstUntil = until
            burst?.acquire(ms)
        }
    }

    @Synchronized
    fun stop() {
        active = false
        holding = false
        burstUntil = 0
        hold?.let { if (it.isHeld) it.release() }
        burst?.let { if (it.isHeld) it.release() }
        hold = null
        burst = null
    }
}
