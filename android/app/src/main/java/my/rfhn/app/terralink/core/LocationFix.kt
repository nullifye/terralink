package my.rfhn.app.terralink.core

import android.Manifest
import android.annotation.SuppressLint
import android.content.Context
import android.content.pm.PackageManager
import android.location.Location
import android.location.LocationManager
import android.os.CancellationSignal
import android.os.SystemClock
import androidx.core.content.ContextCompat
import androidx.core.location.LocationManagerCompat
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withTimeoutOrNull
import kotlin.coroutines.resume

/**
 * The device's position, for sharing in the Emergency Channel. Uses the platform location
 * service only (GPS, or the network provider when GPS is off), so it works without Play services
 * and off-grid. Location is asked for only when someone taps "Share my location".
 */
object LocationFix {
    sealed interface Result {
        data class Fix(val location: Location) : Result
        /** Location services are switched off. */
        data object Off : Result
        /** No fix in time (indoors, or GPS still searching). */
        data object NoFix : Result
        data object NotAllowed : Result
    }

    private const val FRESH_MS = 2 * 60_000L
    private const val RECENT_MS = 10 * 60_000L
    private const val GOOD_ENOUGH_M = 100f
    private const val TIMEOUT_MS = 60_000L

    val permissions = arrayOf(Manifest.permission.ACCESS_FINE_LOCATION, Manifest.permission.ACCESS_COARSE_LOCATION)

    fun allowed(ctx: Context): Boolean = permissions.any {
        ContextCompat.checkSelfPermission(ctx, it) == PackageManager.PERMISSION_GRANTED
    }

    private fun manager(ctx: Context) = ctx.getSystemService(Context.LOCATION_SERVICE) as? LocationManager

    private fun ageMs(l: Location) = (SystemClock.elapsedRealtimeNanos() - l.elapsedRealtimeNanos) / 1_000_000

    /** The newest last-known fix from any provider, if it is younger than [maxAgeMs]. */
    @SuppressLint("MissingPermission")
    private fun lastKnown(lm: LocationManager, maxAgeMs: Long): Location? =
        lm.getProviders(true).mapNotNull { runCatching { lm.getLastKnownLocation(it) }.getOrNull() }
            .filter { ageMs(it) <= maxAgeMs }
            .minByOrNull { ageMs(it) }

    /** A fix no older than 10 minutes that the device already has, for "1.2 km NE of you". Never asks. */
    fun recent(ctx: Context): Location? {
        if (!allowed(ctx)) return null
        val lm = manager(ctx) ?: return null
        return lastKnown(lm, RECENT_MS)
    }

    /** A good fix from the last two minutes, without waiting for one. */
    fun fresh(ctx: Context): Location? {
        if (!allowed(ctx)) return null
        val lm = manager(ctx) ?: return null
        return lastKnown(lm, FRESH_MS)?.takeIf { it.hasAccuracy() && it.accuracy <= GOOD_ENOUGH_M }
    }

    /** A current fix: a fresh, accurate last-known one, or a new one within a minute. */
    @SuppressLint("MissingPermission")
    suspend fun current(ctx: Context): Result {
        if (!allowed(ctx)) return Result.NotAllowed
        val lm = manager(ctx) ?: return Result.NoFix
        if (!LocationManagerCompat.isLocationEnabled(lm)) return Result.Off
        lastKnown(lm, FRESH_MS)?.takeIf { it.hasAccuracy() && it.accuracy <= GOOD_ENOUGH_M }?.let { return Result.Fix(it) }
        // GPS needs precise location; with "Approximate" only, the network provider answers.
        val precise = ContextCompat.checkSelfPermission(ctx, Manifest.permission.ACCESS_FINE_LOCATION) ==
            PackageManager.PERMISSION_GRANTED
        val provider = listOfNotNull(LocationManager.GPS_PROVIDER.takeIf { precise }, LocationManager.NETWORK_PROVIDER)
            .firstOrNull { runCatching { lm.isProviderEnabled(it) }.getOrDefault(false) }
            ?: return if (precise) Result.Off else Result.NoFix
        val fix = withTimeoutOrNull(TIMEOUT_MS) {
            suspendCancellableCoroutine { cont ->
                val cancel = CancellationSignal()
                cont.invokeOnCancellation { cancel.cancel() }
                try {
                    LocationManagerCompat.getCurrentLocation(lm, provider, cancel, ContextCompat.getMainExecutor(ctx)) {
                        if (cont.isActive) cont.resume(it)
                    }
                } catch (_: SecurityException) {
                    cont.resume(null)
                }
            }
        }
        // Fall back to any fix from the last two minutes rather than nothing.
        return (fix ?: lastKnown(lm, FRESH_MS))?.let { Result.Fix(it) } ?: Result.NoFix
    }
}
