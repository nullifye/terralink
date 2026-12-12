package my.rfhn.app.terralink.core

import my.rfhn.app.terralink.net.P2pRole
import my.rfhn.app.terralink.net.P2pState

object Connectivity {
    private val hotspotNames = setOf("ap0", "swlan0", "softap0", "wlan1", "wlan2")

    /** Shown when no IP network is up but Bluetooth links can still carry messages. */
    const val BLUETOOTH_ONLY = "Bluetooth only"

    fun current(p2p: P2pState, bluetooth: Boolean): ConnectivityInfo {
        val ifs = uniffi.terralink_core.networkInterfaces()
        val p2pIf = ifs.firstOrNull { it.name.startsWith("p2p") }
        when (p2p.role) {
            P2pRole.HOST -> return ConnectivityInfo("Wi-Fi Direct · host", p2pIf?.ipAddress ?: "192.168.49.1")
            P2pRole.CLIENT -> return ConnectivityInfo("Wi-Fi Direct · client", p2pIf?.ipAddress)
            P2pRole.NONE -> {}
        }
        p2pIf?.let { return ConnectivityInfo("Wi-Fi Direct", it.ipAddress) }
        ifs.firstOrNull { it.name in hotspotNames || it.ipAddress.startsWith("192.168.43.") }?.let {
            return ConnectivityInfo("Hotspot · host", it.ipAddress)
        }
        ifs.firstOrNull { it.name.startsWith("wlan") }?.let {
            val mode = if (it.ipAddress.startsWith("172.20.10.")) "Hotspot · client" else "Local LAN"
            return ConnectivityInfo(mode, it.ipAddress)
        }
        ifs.firstOrNull { !it.name.startsWith("rmnet") && !it.name.startsWith("tun") }?.let {
            return ConnectivityInfo("Local network", it.ipAddress)
        }
        return ConnectivityInfo(if (bluetooth) BLUETOOTH_ONLY else "Offline", null)
    }
}
