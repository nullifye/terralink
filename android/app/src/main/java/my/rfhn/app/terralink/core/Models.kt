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
}

data class ActiveCall(val peerId: String, val state: CallState, val mode: CallMode)

enum class BeaconMode(val seconds: UInt, val label: String) {
    EMERGENCY(5u, "Emergency · 5 s"),
    ECO(30u, "Eco · 30 s"),
}

data class ConnectivityInfo(val mode: String, val address: String?)
