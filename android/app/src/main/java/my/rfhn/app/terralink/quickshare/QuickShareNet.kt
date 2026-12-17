package my.rfhn.app.terralink.quickshare

import android.Manifest
import android.annotation.SuppressLint
import android.bluetooth.BluetoothManager
import android.bluetooth.le.AdvertiseCallback
import android.bluetooth.le.AdvertiseData
import android.bluetooth.le.AdvertiseSettings
import android.content.Context
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.ParcelUuid
import android.util.Log
import androidx.annotation.RequiresApi
import androidx.core.content.ContextCompat
import java.net.Inet4Address
import java.net.Inet6Address
import java.net.InetAddress
import java.net.NetworkInterface

/**
 * How devices find each other: this phone's announcement on the Wi-Fi, the search for others, and
 * the Bluetooth signal that makes nearby phones show themselves. Android's own service does the
 * first two. Everything here runs on the main thread.
 */
class QuickShareNet(
    private val context: Context,
    private val serviceType: String,
    private val onChange: (List<Service>) -> Unit,
) {
    /** A device's announcement; `to` holds "host:port" entries. */
    data class Service(val name: String, val txt: String, val to: List<String>)

    private companion object {
        const val TAG = "QuickShare"
        const val TXT_KEY = "n"
        /** Older Android tells the details only once; they change when a phone scans the code. */
        const val ASK_AGAIN_MS = 3_000L
        val SIGNAL: ParcelUuid = ParcelUuid.fromString("0000fe2c-0000-1000-8000-00805f9b34fb")
        /** Model id, version 0 and type 0 ("tell people about it"), then the sending power (-66 dBm). */
        val SIGNAL_DATA = byteArrayOf(0xfc.toByte(), 0x12, 0x8e.toByte(), 0x00, 66)
    }

    private val main = Handler(Looper.getMainLooper())
    private val nsd = context.getSystemService(Context.NSD_SERVICE) as NsdManager

    // ---- This phone's announcement ----

    private var announced: NsdManager.RegistrationListener? = null

    fun announce(name: String, txt: String, port: Int, onFailed: () -> Unit) {
        withdraw()
        val info = NsdServiceInfo().apply {
            serviceName = name
            serviceType = this@QuickShareNet.serviceType
            this.port = port
            setAttribute(TXT_KEY, txt)
        }
        val listener = object : NsdManager.RegistrationListener {
            override fun onServiceRegistered(info: NsdServiceInfo) {}
            override fun onServiceUnregistered(info: NsdServiceInfo) {}
            override fun onUnregistrationFailed(info: NsdServiceInfo, error: Int) {}
            override fun onRegistrationFailed(info: NsdServiceInfo, error: Int) {
                Log.w(TAG, "announcing failed: $error")
                main.post {
                    if (announced === this) {
                        announced = null
                        onFailed()
                    }
                }
            }
        }
        announced = listener
        runCatching { nsd.registerService(info, NsdManager.PROTOCOL_DNS_SD, listener) }.onFailure {
            Log.w(TAG, "announcing failed", it)
            announced = null
            onFailed()
        }
    }

    fun withdraw() {
        announced?.let { runCatching { nsd.unregisterService(it) } }
        announced = null
    }

    // ---- Other devices ----

    private var search: Search? = null

    val searching get() = search != null

    fun search() {
        if (search == null) search = Search().also { it.start() }
        signal(true)
    }

    fun stopSearch() {
        signal(false)
        search?.stop()
        search = null
    }

    private inner class Search : NsdManager.DiscoveryListener {
        private val found = LinkedHashMap<String, Service>()
        /** By service name: how to stop watching it (Android 14+). */
        private val watched = HashMap<String, () -> Unit>()
        /** Older Android looks up one at a time. */
        private val queue = ArrayDeque<NsdServiceInfo>()
        private var asking = false

        fun start() {
            runCatching { nsd.discoverServices(serviceType, NsdManager.PROTOCOL_DNS_SD, this) }
                .onFailure { Log.w(TAG, "searching failed", it) }
        }

        fun stop() {
            runCatching { nsd.stopServiceDiscovery(this) }
            watched.values.forEach { it() }
            watched.clear()
            queue.clear()
        }

        private fun ifCurrent(run: () -> Unit) {
            main.post { if (search === this) run() }
        }

        override fun onDiscoveryStarted(type: String) {}
        override fun onDiscoveryStopped(type: String) {}
        override fun onStopDiscoveryFailed(type: String, error: Int) {}
        override fun onStartDiscoveryFailed(type: String, error: Int) {
            Log.w(TAG, "searching failed: $error")
        }

        override fun onServiceFound(info: NsdServiceInfo) = ifCurrent {
            val name = info.serviceName
            if (name in watched) return@ifCurrent
            if (Build.VERSION.SDK_INT >= 34) {
                watch(info)
            } else {
                watched[name] = {}
                ask(info)
            }
        }

        override fun onServiceLost(info: NsdServiceInfo) = ifCurrent {
            watched.remove(info.serviceName)?.invoke()
            queue.removeAll { it.serviceName == info.serviceName }
            if (found.remove(info.serviceName) != null) onChange(found.values.toList())
        }

        fun update(name: String, info: NsdServiceInfo) = ifCurrent {
            if (name !in watched) return@ifCurrent
            val txt = info.attributes[TXT_KEY]?.let { String(it, Charsets.US_ASCII) } ?: return@ifCurrent
            val to = addresses(info)
            if (to.isEmpty()) return@ifCurrent
            val service = Service(name, txt, to)
            if (found.put(name, service) != service) onChange(found.values.toList())
        }

        @RequiresApi(34)
        private fun watch(info: NsdServiceInfo) {
            val name = info.serviceName
            val watcher = object : NsdManager.ServiceInfoCallback {
                override fun onServiceInfoCallbackRegistrationFailed(error: Int) {
                    ifCurrent { watched.remove(name) }
                }
                override fun onServiceUpdated(info: NsdServiceInfo) = update(name, info)
                override fun onServiceLost() {}
                override fun onServiceInfoCallbackUnregistered() {}
            }
            watched[name] = { runCatching { nsd.unregisterServiceInfoCallback(watcher) } }
            runCatching { nsd.registerServiceInfoCallback(info, ContextCompat.getMainExecutor(context), watcher) }
                .onFailure { watched.remove(name) }
        }

        private fun ask(info: NsdServiceInfo) {
            queue.addLast(info)
            askNext()
        }

        @Suppress("DEPRECATION") // Its replacement needs Android 14.
        private fun askNext() {
            if (asking) return
            val next = queue.removeFirstOrNull() ?: return
            val name = next.serviceName
            asking = true
            val answer = object : NsdManager.ResolveListener {
                override fun onServiceResolved(info: NsdServiceInfo) {
                    update(name, info)
                    done()
                }
                override fun onResolveFailed(info: NsdServiceInfo, error: Int) = done()
                private fun done() {
                    ifCurrent {
                        asking = false
                        main.postDelayed({ if (search === this@Search && name in watched) ask(next) }, ASK_AGAIN_MS)
                        askNext()
                    }
                }
            }
            runCatching { nsd.resolveService(next, answer) }.onFailure { asking = false }
        }
    }

    /** Empty for a service on this phone itself, such as its built-in Quick Share. */
    private fun addresses(info: NsdServiceInfo): List<String> {
        @Suppress("DEPRECATION")
        val hosts = if (Build.VERSION.SDK_INT >= 34) info.hostAddresses else listOfNotNull(info.host)
        val own = runCatching {
            NetworkInterface.getNetworkInterfaces().toList().flatMap { it.inetAddresses.toList() }.map(::plain).toSet()
        }.getOrDefault(emptySet())
        if (hosts.any { plain(it) in own }) return emptyList()
        return hosts.mapNotNull { a ->
            when (a) {
                is Inet4Address -> "${a.hostAddress}:${info.port}"
                is Inet6Address -> {
                    if (!a.isLinkLocalAddress) return@mapNotNull "[${plain(a)}]:${info.port}"
                    // Only means something together with its network interface.
                    val scope = a.scopeId.takeIf { it > 0 } ?: interfaceOf(info) ?: return@mapNotNull null
                    "[${plain(a)}%$scope]:${info.port}"
                }
                else -> null
            }
        }
    }

    private fun plain(a: InetAddress) = a.hostAddress.orEmpty().substringBefore('%')

    private fun interfaceOf(info: NsdServiceInfo): Int? {
        if (Build.VERSION.SDK_INT < 33) return null
        val cm = context.getSystemService(ConnectivityManager::class.java)
        val name = info.network?.let { cm.getLinkProperties(it) }?.interfaceName ?: return null
        return runCatching { NetworkInterface.getByName(name)?.index }.getOrNull()
    }

    // ---- The Bluetooth signal ----

    private var signalling: AdvertiseCallback? = null

    /** Nearby phones show themselves on the Wi-Fi only while they hear this. Without it, the code still works. */
    @SuppressLint("MissingPermission") // checked below
    private fun signal(on: Boolean) {
        if (on == (signalling != null)) return
        val adapter = (context.getSystemService(Context.BLUETOOTH_SERVICE) as? BluetoothManager)?.adapter
        runCatching {
            val advertiser = adapter?.bluetoothLeAdvertiser
            signalling?.let { advertiser?.stopAdvertising(it) }
            signalling = null
            val allowed = Build.VERSION.SDK_INT < 31 ||
                ContextCompat.checkSelfPermission(context, Manifest.permission.BLUETOOTH_ADVERTISE) == PackageManager.PERMISSION_GRANTED
            if (!on || advertiser == null || !allowed) return
            val callback = object : AdvertiseCallback() {
                override fun onStartFailure(error: Int) {
                    Log.w(TAG, "the Bluetooth signal failed: $error")
                }
            }
            advertiser.startAdvertising(
                AdvertiseSettings.Builder()
                    .setAdvertiseMode(AdvertiseSettings.ADVERTISE_MODE_LOW_LATENCY)
                    .setTxPowerLevel(AdvertiseSettings.ADVERTISE_TX_POWER_MEDIUM)
                    .setConnectable(false)
                    .build(),
                AdvertiseData.Builder()
                    .setIncludeDeviceName(false)
                    .addServiceUuid(SIGNAL)
                    .addServiceData(SIGNAL, SIGNAL_DATA)
                    .build(),
                callback,
            )
            signalling = callback
        }.onFailure { Log.w(TAG, "the Bluetooth signal failed", it) }
    }
}
