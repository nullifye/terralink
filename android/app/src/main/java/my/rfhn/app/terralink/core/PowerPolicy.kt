package my.rfhn.app.terralink.core

/** When the radio runs in full, when it saves battery, and when it may start by itself. No Android types: unit tested. */
object PowerPolicy {
    /** Below this (and not charging) Emergency mode works like Eco… */
    const val LOW_PERCENT = 15
    /** …until the battery is back at this, so it doesn't flip back and forth around one level. */
    const val RECOVERED_PERCENT = 20

    /** `percent` outside 0–100 means the level is unknown. */
    fun lowBattery(wasLow: Boolean, percent: Int, charging: Boolean): Boolean = when {
        charging || percent !in 0..100 -> false
        percent < LOW_PERCENT -> true
        percent >= RECOVERED_PERCENT -> false
        else -> wasLow
    }

    fun effectiveMode(chosen: BeaconMode, lowBattery: Boolean): BeaconMode = if (lowBattery) BeaconMode.ECO else chosen

    /** Emergency mode, calls and an active SOS keep the processor awake; otherwise it wakes in bursts. */
    fun keepAwake(effective: BeaconMode, inCall: Boolean, sos: Boolean = false): Boolean =
        inCall || sos || effective == BeaconMode.EMERGENCY

    /** Whether the radio may start without the user opening the app. Never after they stopped it. */
    fun mayStart(cause: StartCause, wanted: Boolean, hasIdentity: Boolean, startAfterReboot: Boolean): Boolean =
        wanted && hasIdentity && (cause != StartCause.REBOOT || startAfterReboot)
}

/** Why the radio started, for the service log. */
enum class StartCause(val label: String) {
    APP("app opened"),
    SWIPE("after leaving Recents"),
    UPDATE("after an update"),
    REBOOT("after a reboot"),
    CHECK("found stopped by the regular check"),
    SYSTEM("restarted by Android"),
}
