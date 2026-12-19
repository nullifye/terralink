package my.rfhn.app.terralink.core

import android.annotation.SuppressLint
import android.content.Context
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import my.rfhn.app.terralink.audio.AlertSounder
import my.rfhn.app.terralink.service.KeepAwake
import my.rfhn.app.terralink.service.Notifications
import uniffi.terralink_core.ActiveSos
import uniffi.terralink_core.AlertKind
import uniffi.terralink_core.AlertState
import uniffi.terralink_core.LoudAlert
import uniffi.terralink_core.SharedLocation
import uniffi.terralink_core.TerraLinkException
import kotlin.math.roundToInt

/**
 * Ring and SOS. The core decides who may make this phone sound and tells the other side what
 * happened; this plays the sound, shows the alert, and holds what the screens need.
 */
@SuppressLint("StaticFieldLeak") // the application context
object AlertCenter {
    private lateinit var app: Context
    private lateinit var sounder: AlertSounder
    private val scope get() = NodeRepository.scope

    private val _alerts = MutableStateFlow<List<LoudAlert>>(emptyList())
    /** From others and not yet answered here, the most urgent first. */
    val alerts: StateFlow<List<LoudAlert>> = _alerts.asStateFlow()

    private val _sounding = MutableStateFlow<LoudAlert?>(null)
    /** The alert this phone is sounding for now. */
    val sounding: StateFlow<LoudAlert?> = _sounding.asStateFlow()

    private val _sos = MutableStateFlow<ActiveSos?>(null)
    /** This phone's own SOS. */
    val sos: StateFlow<ActiveSos?> = _sos.asStateFlow()

    /** Where the search for this phone's own location stands, for the SOS screen. */
    enum class Locating { IDLE, SEARCHING, NOT_FOUND }
    private val _locating = MutableStateFlow(Locating.IDLE)
    val locating: StateFlow<Locating> = _locating.asStateFlow()

    private val _rings = MutableStateFlow<Map<String, AlertState>>(emptyMap())
    /** Devices this phone rang, by PeerID. */
    val rings: StateFlow<Map<String, AlertState>> = _rings.asStateFlow()

    private val _loud = MutableStateFlow(true)
    /** Trusted people can make this phone sound. */
    val loud: StateFlow<Boolean> = _loud.asStateFlow()

    fun init(context: Context) {
        app = context.applicationContext
        // Called on the main thread, and handled there before another alert can start.
        sounder = AlertSounder(app, ::finished)
    }

    // ---------------------------------------------------------------- node

    fun nodeStarted() {
        _loud.value = uniffi.terralink_core.getLoudAlerts()
        _sos.value = uniffi.terralink_core.activeSos()
    }

    fun nodeStopped() {
        scope.launch(Dispatchers.Main) {
            quiet()
            _alerts.value.forEach { Notifications.cancelAlert(app, it) }
            _alerts.value = emptyList()
        }
        _rings.value = emptyMap()
        _sos.value = null
    }

    fun setLoud(on: Boolean) {
        _loud.value = on
        uniffi.terralink_core.setLoudAlerts(on)
    }

    // ---------------------------------------------------------------- from others

    fun onAlert(alert: LoudAlert) {
        KeepAwake.burst(if (alert.active) (alert.soundSecs.toLong() + 10) * 1000 else KeepAwake.ACTIVITY_MS)
        scope.launch(Dispatchers.Main) { if (alert.active) show(alert) else remove(alert) }
    }

    /** Answered here: a newer location doesn't bring it back. Main thread only. */
    private val handled = mutableSetOf<Pair<String, UInt>>()
    private val notified = mutableSetOf<Pair<String, UInt>>()

    private fun key(a: LoudAlert) = a.peerId to a.id

    private fun same(a: LoudAlert, b: LoudAlert) = a.peerId == b.peerId && a.id == b.id

    private fun show(alert: LoudAlert) {
        if (key(alert) in handled) return
        if (_alerts.value.any { same(it, alert) }) {
            // The same one, with a newer location.
            _alerts.update { l -> l.map { if (same(it, alert)) alert else it } }
            return
        }
        _alerts.update { l -> (l + alert).sortedBy { if (it.kind == AlertKind.SOS) 0 else 1 } }
        val state = if (alert.loud) sound(alert) else AlertState.ON_SCREEN
        answer(alert, state)
        val ownSound = blocked && _sounding.value?.let { same(it, alert) } == true
        if (!NodeRepository.uiVisible || ownSound) notify(alert, ownSound)
    }

    private fun notify(alert: LoudAlert, ownSound: Boolean = false) {
        notified += key(alert)
        Notifications.showAlert(app, alert, ownSound)
    }

    /** The app left the screen: what is still open stays within reach as a notification. */
    fun uiHidden() = _alerts.value.filter { key(it) !in notified }.forEach { notify(it) }

    /** Android kept the app from sounding: its notification does it, at the owner's alarm volume. */
    private var blocked = false

    private fun sound(alert: LoudAlert): AlertState {
        blocked = false
        val current = _sounding.value
        // A ring never takes over from an SOS.
        if (current?.kind == AlertKind.SOS && alert.kind == AlertKind.RING) return AlertState.ON_SCREEN
        current?.let {
            quiet()
            answer(it, AlertState.FINISHED)
        }
        val outcome = sounder.start(alert.kind, alert.soundSecs.toLong() * 1000, inCall = NodeRepository.call.value != null)
        _sounding.value = alert
        return when (outcome) {
            AlertSounder.Outcome.SOUNDING -> AlertState.SOUNDING
            AlertSounder.Outcome.IN_CALL -> AlertState.ON_SCREEN
            AlertSounder.Outcome.TOTAL_SILENCE -> AlertState.TOTAL_SILENCE
            AlertSounder.Outcome.BLOCKED -> {
                blocked = true
                ServiceLog.add("Android kept an alert from sounding at full volume")
                AlertState.SOUNDING
            }
        }
    }

    /** The sound ran for its whole time. */
    private fun finished() {
        val a = _sounding.value ?: return
        quiet()
        // The other side still reads "Can't sound" or "Shown" when there was nothing to hear.
        if (sounder.heard) answer(a, AlertState.FINISHED)
    }

    private fun quiet() {
        sounder.stop()
        val a = _sounding.value ?: return
        _sounding.value = null
        if (blocked) {
            // Its notification was the sound: a silent one takes its place.
            blocked = false
            Notifications.cancelAlert(app, a)
            notify(a)
        }
    }

    private fun remove(alert: LoudAlert) {
        if (_sounding.value?.let { same(it, alert) } == true) quiet()
        _alerts.update { l -> l.filterNot { same(it, alert) } }
        handled += key(alert)
        notified -= key(alert)
        Notifications.cancelAlert(app, alert)
    }

    private fun answer(alert: LoudAlert, state: AlertState) {
        scope.launch { uniffi.terralink_core.answerAlert(alert.peerId, alert.id, state) }
    }

    /** Stops the sound and takes the alert off the screen. */
    fun silence(alert: LoudAlert) {
        answer(alert, AlertState.SILENCED)
        remove(alert)
    }

    /** Tells them help is coming, and sends that as a message too. */
    fun onMyWay(alert: LoudAlert) {
        answer(alert, AlertState.ON_MY_WAY)
        remove(alert)
    }

    /** A volume key: quiet now, the alert stays on screen. False when nothing sounds. */
    fun hush(): Boolean {
        val a = _sounding.value ?: return false
        quiet()
        answer(a, AlertState.SILENCED)
        return true
    }

    /** A call needs the speaker and the ear. */
    fun callConnected() {
        scope.launch(Dispatchers.Main) {
            val a = _sounding.value ?: return@launch
            quiet()
            answer(a, AlertState.FINISHED)
        }
    }

    // ---------------------------------------------------------------- ring someone

    fun onRingState(peerId: String, state: AlertState) {
        _rings.update { it + (peerId to state) }
    }

    /** Null when it is on its way, else why not. */
    fun ring(peerId: String): String? = try {
        uniffi.terralink_core.ringPeer(peerId)
        null
    } catch (e: TerraLinkException.PeerNeedsAlerts) {
        "Needs TerraLink 1.1.0 or later"
    } catch (e: TerraLinkException.PeerNotFound) {
        "Not reachable"
    } catch (e: Exception) {
        "Failed: ${describe(e)}"
    }

    fun stopRing(peerId: String) = uniffi.terralink_core.stopRing(peerId)

    // ---------------------------------------------------------------- our SOS

    fun onSosChanged() {
        KeepAwake.burst()
        scope.launch { _sos.value = uniffi.terralink_core.activeSos() }
    }

    /** Goes out at once; a location that takes longer follows by itself. Null, or why it failed. */
    suspend fun sendSos(): String? = withContext(Dispatchers.IO) {
        val known = LocationFix.fresh(app)
        try {
            uniffi.terralink_core.sendSos(known?.let(::shared))
        } catch (e: Exception) {
            return@withContext "Could not send the SOS: ${describe(e)}"
        }
        _sos.value = uniffi.terralink_core.activeSos()
        if (known == null) findLocation()
        null
    }

    /** Looks for this phone's location and sends it, while an SOS is active. */
    fun findLocation() {
        if (_locating.value == Locating.SEARCHING) return
        _locating.value = Locating.SEARCHING
        scope.launch {
            val r = LocationFix.current(app)
            if (r is LocationFix.Result.Fix) {
                uniffi.terralink_core.setSosLocation(shared(r.location))
                _locating.value = Locating.IDLE
            } else {
                _locating.value = Locating.NOT_FOUND
            }
        }
    }

    fun endSos() {
        _locating.value = Locating.IDLE
        scope.launch {
            uniffi.terralink_core.endSos()
            _sos.value = uniffi.terralink_core.activeSos()
        }
    }

    private fun shared(l: android.location.Location) = SharedLocation(
        l.latitude, l.longitude, if (l.hasAccuracy()) l.accuracy.roundToInt().coerceAtLeast(0).toUInt() else null,
    )
}
