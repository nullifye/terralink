package my.rfhn.app.terralink.service

import android.annotation.SuppressLint
import android.app.AlarmManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.SystemClock
import my.rfhn.app.terralink.core.NodeRepository
import my.rfhn.app.terralink.core.PowerPolicy
import my.rfhn.app.terralink.core.ServiceLog
import my.rfhn.app.terralink.core.StartCause

/**
 * Starts the radio again after an app update, a reboot or a swipe from Recents, and checks on it
 * every 10 to 20 minutes: a stopped service is started, a sleeping one gets a moment to beacon
 * and exchange messages. Never starts it after "Stop radio & quit".
 */
class RestartReceiver : BroadcastReceiver() {
    override fun onReceive(ctx: Context, intent: Intent) {
        when (intent.action) {
            Intent.ACTION_MY_PACKAGE_REPLACED -> startIfWanted(ctx, StartCause.UPDATE)
            Intent.ACTION_BOOT_COMPLETED -> startIfWanted(ctx, StartCause.REBOOT)
            ACTION_SWIPED -> startIfWanted(ctx, StartCause.SWIPE)
            ACTION_CHECK -> {
                if (!NodeRepository.running.value) {
                    startIfWanted(ctx, StartCause.CHECK)
                } else if (!KeepAwake.holding) {
                    KeepAwake.burst(KeepAwake.CHECK_MS)
                    NodeRepository.wakeMesh()
                }
                // Ends by itself once the user stops the radio.
                if (NodeRepository.radioWanted) scheduleCheck(ctx)
            }
        }
    }

    companion object {
        private const val ACTION_SWIPED = "my.rfhn.app.terralink.SWIPED"
        private const val ACTION_CHECK = "my.rfhn.app.terralink.CHECK"
        private const val SWIPE_DELAY_MS = 1_000L
        /** In deep sleep Android allows such an alarm only about every 9 minutes. */
        private const val CHECK_EVERY_MS = 10 * 60_000L

        fun startIfWanted(ctx: Context, cause: StartCause) {
            if (NodeRepository.running.value) return
            val ok = PowerPolicy.mayStart(
                cause, NodeRepository.radioWanted, NodeRepository.hasIdentity(), NodeRepository.startAfterReboot.value,
            )
            if (!ok) return
            try {
                TerraLinkService.start(ctx, cause)
            } catch (e: IllegalStateException) {
                // Android 12+ refuses background starts unless battery optimisation is off.
                blocked(ctx, cause)
            }
        }

        /** Android refused to start the radio: say so instead of staying silently offline. */
        fun blocked(ctx: Context, cause: StartCause?) {
            ServiceLog.add("start blocked by Android" + (cause?.let { " (${it.label})" } ?: ""))
            Notifications.showRadioOff(ctx)
        }

        /** Swiped from Recents: some phones kill the process next. If it survived, this does nothing. */
        fun scheduleSwipeRestart(ctx: Context) = schedule(ctx, ACTION_SWIPED, SWIPE_DELAY_MS)

        fun scheduleCheck(ctx: Context) = schedule(ctx, ACTION_CHECK, CHECK_EVERY_MS)

        fun cancelAll(ctx: Context) {
            val am = ctx.getSystemService(AlarmManager::class.java)
            am.cancel(pending(ctx, ACTION_SWIPED))
            am.cancel(pending(ctx, ACTION_CHECK))
        }

        private fun pending(ctx: Context, action: String) = PendingIntent.getBroadcast(
            ctx, 20, Intent(ctx, RestartReceiver::class.java).setAction(action),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        /**
         * Exact where Android allows it: apps with battery optimisation off need no permission for
         * that. Some phones stretch even exact alarms: realme gives the 10-minute check a window of
         * another 7.5 minutes.
         */
        @SuppressLint("MissingPermission")
        private fun schedule(ctx: Context, action: String, delayMs: Long) {
            val am = ctx.getSystemService(AlarmManager::class.java)
            val at = SystemClock.elapsedRealtime() + delayMs
            val pi = pending(ctx, action)
            try {
                am.setExactAndAllowWhileIdle(AlarmManager.ELAPSED_REALTIME_WAKEUP, at, pi)
                return
            } catch (_: SecurityException) {
            }
            am.setAndAllowWhileIdle(AlarmManager.ELAPSED_REALTIME_WAKEUP, at, pi)
        }
    }
}
