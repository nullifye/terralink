package my.rfhn.app.terralink.net

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import androidx.core.content.ContextCompat

/**
 * Calls [onChange] when a network comes up, goes away or changes address, and when this phone's
 * hotspot starts or stops (hosting a hotspot is not reported as a network). Callbacks arrive on
 * system threads, often several at once: the caller debounces.
 */
class NetworkWatch(private val context: Context, private val onChange: () -> Unit) {
    private val cm = context.getSystemService(ConnectivityManager::class.java)
    private var callback: ConnectivityManager.NetworkCallback? = null
    private var receiver: BroadcastReceiver? = null

    @Synchronized
    fun start() {
        if (callback != null) return
        val cb = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) = onChange()
            override fun onLost(network: Network) = onChange()
            override fun onLinkPropertiesChanged(network: Network, lp: LinkProperties) = onChange()
        }
        // Off-grid Wi-Fi has no internet, so don't require it.
        val request = NetworkRequest.Builder()
            .removeCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
            .build()
        if (runCatching { cm?.registerNetworkCallback(request, cb) }.isSuccess) callback = cb
        val r = object : BroadcastReceiver() {
            override fun onReceive(c: Context, i: Intent) = onChange()
        }
        // A protected system broadcast: other apps can't send it, and all it does is trigger a refresh.
        runCatching {
            ContextCompat.registerReceiver(context, r, IntentFilter(TETHER_STATE_CHANGED), ContextCompat.RECEIVER_EXPORTED)
            receiver = r
        }
    }

    @Synchronized
    fun stop() {
        callback?.let { runCatching { cm?.unregisterNetworkCallback(it) } }
        callback = null
        receiver?.let { runCatching { context.unregisterReceiver(it) } }
        receiver = null
    }

    private companion object {
        const val TETHER_STATE_CHANGED = "android.net.conn.TETHER_STATE_CHANGED"
    }
}
