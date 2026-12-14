package my.rfhn.app.terralink.core

import uniffi.terralink_core.CallMode
import uniffi.terralink_core.CallState

sealed interface Channel {
    val key: String

    data object Emergency : Channel {
        override val key = "#emergency"
    }

    data class Peer(val peerId: String) : Channel {
        override val key get() = peerId
    }

    /** A group chat: flooded like the Emergency Channel, readable only by its members. */
    data class Group(val groupId: String) : Channel {
        override val key get() = PREFIX + groupId

        companion object {
            const val PREFIX = "#group:"
        }
    }

    companion object {
        /** The channel a key (from [key], e.g. in a notification) stands for. */
        fun fromKey(key: String): Channel = when {
            key == Emergency.key -> Emergency
            key.startsWith(Group.PREFIX) -> Group(key.removePrefix(Group.PREFIX))
            else -> Peer(key)
        }
    }
}

/**
 * The call in progress. [peerId] is the other device, or for a group call ([groupId] set) the
 * host: this device's own id when it hosts. Who is in a group call and who is talking are kept
 * in [NodeRepository.participants] and [NodeRepository.talking], which change more often.
 */
data class ActiveCall(val peerId: String, val state: CallState, val mode: CallMode, val groupId: String? = null)

enum class BeaconMode(val seconds: UInt, val label: String) {
    EMERGENCY(5u, "Emergency · 5 s"),
    ECO(30u, "Eco · 30 s"),
}

data class ConnectivityInfo(val mode: String, val address: String?)

/** "0:12": a voice message's length (or what is left of it while it plays). */
fun clipDuration(ms: Long): String {
    val secs = ((ms + 500) / 1000).coerceAtLeast(0)
    return "%d:%02d".format(secs / 60, secs % 60)
}

/**
 * A message's one-line preview (conversation lists, notifications): "Voice message (0:12)" for a
 * voice message, else its text with a location line shortened to "📍 Location".
 */
fun messagePreview(m: uniffi.terralink_core.ChatMessage): String {
    val voice = m.voice
    return if (voice != null) "Voice message (${clipDuration(voice.durationMs.toLong())})"
    else uniffi.terralink_core.locationPreview(m.text)
}
