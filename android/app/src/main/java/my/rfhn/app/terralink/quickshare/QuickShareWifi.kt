package my.rfhn.app.terralink.quickshare

import android.annotation.SuppressLint
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothSocket
import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.wifi.WifiNetworkSpecifier
import android.net.wifi.p2p.WifiP2pConfig
import android.net.wifi.p2p.WifiP2pGroup
import android.net.wifi.p2p.WifiP2pInfo
import android.net.wifi.p2p.WifiP2pManager
import android.os.Build
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.os.SystemClock
import android.util.Log
import androidx.core.content.edit
import uniffi.terralink_core.QuickShareBluetooth
import uniffi.terralink_core.QuickShareInbox
import uniffi.terralink_core.QuickShareNetwork
import java.io.IOException
import java.net.InetSocketAddress
import java.net.Socket
import java.security.SecureRandom
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference

private const val TAG = "QuickShare"

/**
 * One Quick Share connection over Bluetooth and the temporary Wi-Fi network it moves to. `device`
 * is null when the other one connected to this phone. Called on the library's threads, where an
 * exception would end the app: everything is caught.
 */
@SuppressLint("MissingPermission", "NewApi") // Only made when QuickShareBle has what it needs.
class QuickShareLink(
    private val context: Context,
    private val device: BluetoothDevice?,
    /** 0: it opens no channel, so this phone connects through GATT. */
    private val psm: Int,
    /** Set when the device connected to this phone's own service. */
    private val host: GattHost? = null,
) : QuickShareBluetooth {
    @Volatile var closed = false
        private set
    @Volatile private var connecting: BluetoothSocket? = null
    @Volatile private var client: GattClient? = null

    private fun <T> safely(otherwise: T, run: () -> T): T = try {
        run()
    } catch (e: Throwable) {
        Log.w(TAG, "no link: ${e.message}")
        otherwise
    }

    override fun openChannel(): Int = safely(-1) {
        // The first try often fails while the phone is also scanning.
        for (attempt in 1..3) {
            if (closed) break
            val s = device?.createInsecureL2capChannel(psm) ?: break
            connecting = s
            try {
                s.connect()
                return@safely carry(s)
            } catch (e: IOException) {
                Log.i(TAG, "Bluetooth connection failed: ${e.message}")
                runCatching { s.close() }
            } finally {
                connecting = null
            }
            Thread.sleep(300)
        }
        -1
    }

    override fun byGatt(): Boolean = psm == 0 && host == null

    override fun openGatt(inbox: QuickShareInbox): UInt = safely(0u) {
        val d = device ?: return@safely 0u
        for (attempt in 1..2) {
            if (closed) break
            val c = GattClient(context, d)
            client = c
            if (c.open()) {
                val max = c.listen(inbox)
                if (max > 0) return@safely max.toUInt()
                c.close()
            }
            Thread.sleep(300)
        }
        0u
    }

    override fun gattSend(packet: ByteArray): Boolean = safely(false) {
        val d = device ?: return@safely false
        host?.indicate(d, packet) ?: client?.send(packet) ?: false
    }

    override fun gattClose() {
        safely(Unit) {
            client?.close()
            if (device != null) host?.drop(device)
        }
    }

    override fun createNetwork(): QuickShareNetwork? = safely(null) { QuickShareWifi.create(context, this) }

    override fun joinNetwork(network: QuickShareNetwork, port: UShort): Int =
        safely(-1) { QuickShareWifi.join(context, this, network, port.toInt()) }

    override fun close() = safely(Unit) {
        closed = true
        runCatching { connecting?.close() }
        client?.close()
        QuickShareWifi.leave(context, this)
    }
}

/**
 * The temporary network: a Wi-Fi Direct group made or joined by this phone. Nothing here runs on
 * the main thread. A group that was made by hand (WifiDirect) is never touched.
 */
@SuppressLint("MissingPermission", "NewApi")
object QuickShareWifi {
    private const val PREFIX = "DIRECT-QS"
    private const val PATIENCE_MS = 18_000L
    private const val LETTERS = "abcdefghijkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789"
    private const val KEY_NETWORK = "network"

    /** Quick Share has a network, or is making one: not something for the chats. */
    @Volatile var active = false
        private set

    /** A group that isn't ours was in the way the last time. */
    @Volatile var blocked = false
        private set

    private val lock = Any()
    private var owner: QuickShareLink? = null
    private var channel: WifiP2pManager.Channel? = null
    private var hotspot: ConnectivityManager.NetworkCallback? = null
    /** Their descriptors are shared with the library, so they stay open until the end. */
    private val sockets = mutableListOf<Socket>()

    private fun prefs(ctx: Context) = ctx.getSharedPreferences("quick_share", Context.MODE_PRIVATE)
    private fun manager(ctx: Context) = ctx.getSystemService(Context.WIFI_P2P_SERVICE) as? WifiP2pManager

    private fun channel(ctx: Context): WifiP2pManager.Channel? = synchronized(lock) {
        channel ?: manager(ctx)?.initialize(ctx.applicationContext, Looper.getMainLooper()) { synchronized(lock) { channel = null } }
            ?.also { channel = it }
    }

    /** Waits for an answer that arrives on the main thread. */
    private fun <T> ask(ms: Long = 3_000, start: ((T?) -> Unit) -> Unit): T? {
        val answer = AtomicReference<T?>()
        val done = CountDownLatch(1)
        start {
            answer.set(it)
            done.countDown()
        }
        done.await(ms, TimeUnit.MILLISECONDS)
        return answer.get()
    }

    private fun act(what: String, start: (WifiP2pManager.ActionListener) -> Unit): Boolean = ask<Boolean>(5_000) { tell ->
        start(object : WifiP2pManager.ActionListener {
            override fun onSuccess() = tell(true)
            override fun onFailure(reason: Int) {
                Log.i(TAG, "$what failed: $reason")
                tell(false)
            }
        })
    } ?: false

    private fun group(m: WifiP2pManager, c: WifiP2pManager.Channel): WifiP2pGroup? = ask { tell -> m.requestGroupInfo(c) { tell(it) } }

    /** Waits until this phone is in a group. */
    private fun formed(m: WifiP2pManager, c: WifiP2pManager.Channel, link: QuickShareLink, asOwner: Boolean, until: Long): WifiP2pInfo? {
        while (SystemClock.elapsedRealtime() < until && !link.closed) {
            val info = ask<WifiP2pInfo> { tell -> m.requestConnectionInfo(c) { tell(it) } }
            if (info != null && info.groupFormed && info.isGroupOwner == asOwner && info.groupOwnerAddress != null) return info
            Thread.sleep(200)
        }
        return null
    }

    /** False when Wi-Fi Direct is in use for something else. */
    private fun ready(ctx: Context, m: WifiP2pManager, c: WifiP2pManager.Channel): Boolean {
        val g = group(m, c)
        // Left behind when the app was killed halfway.
        val leftover = g != null && (g.networkName.startsWith(PREFIX) || g.networkName == prefs(ctx).getString(KEY_NETWORK, null))
        blocked = g != null && !leftover
        if (leftover) act("removing the last network") { m.removeGroup(c, it) }
        return !blocked
    }

    private fun begin(ctx: Context, link: QuickShareLink): Boolean = synchronized(lock) {
        if (link.closed || (owner != null && owner !== link)) return false
        owner = link
        active = true
        true
    }

    private fun random(n: Int): String {
        val r = SecureRandom()
        return String(CharArray(n) { LETTERS[r.nextInt(LETTERS.length)] })
    }

    fun create(ctx: Context, link: QuickShareLink): QuickShareNetwork? {
        val m = manager(ctx) ?: return null
        val c = channel(ctx) ?: return null
        if (!begin(ctx, link) || !ready(ctx, m, c)) return null
        val end = SystemClock.elapsedRealtime() + PATIENCE_MS
        for (band in listOf(WifiP2pConfig.GROUP_OWNER_BAND_5GHZ, WifiP2pConfig.GROUP_OWNER_BAND_2GHZ)) {
            if (link.closed) return null
            val name = "$PREFIX-${random(6)}"
            val password = random(12)
            val config = WifiP2pConfig.Builder().setNetworkName(name).setPassphrase(password)
                .enablePersistentMode(false).setGroupOperatingBand(band).build()
            prefs(ctx).edit(commit = true) { putString(KEY_NETWORK, name) }
            if (!act("making a network") { m.createGroup(c, config, it) }) continue
            val until = minOf(end, SystemClock.elapsedRealtime() + 9_000)
            val info = formed(m, c, link, true, until)
            val g = group(m, c)
            if (info != null && g?.networkName == name) {
                Log.i(TAG, "made a network on ${g.frequency} MHz")
                return QuickShareNetwork(true, name, password, g.frequency, info.groupOwnerAddress.hostAddress.orEmpty())
            }
            act("removing the network") { m.removeGroup(c, it) }
        }
        return null
    }

    fun join(ctx: Context, link: QuickShareLink, n: QuickShareNetwork, port: Int): Int {
        if (!begin(ctx, link)) return -1
        val end = SystemClock.elapsedRealtime() + PATIENCE_MS
        return if (n.direct) joinDirect(ctx, link, n, port, end) else joinHotspot(ctx, link, n, port, end)
    }

    private fun joinDirect(ctx: Context, link: QuickShareLink, n: QuickShareNetwork, port: Int, end: Long): Int {
        val m = manager(ctx) ?: return -1
        val c = channel(ctx) ?: return -1
        if (!ready(ctx, m, c)) return -1
        val config = WifiP2pConfig.Builder().setNetworkName(n.ssid).setPassphrase(n.password).enablePersistentMode(false)
            .apply { if (n.frequency > 0) setGroupOperatingFrequency(n.frequency) }.build()
        prefs(ctx).edit(commit = true) { putString(KEY_NETWORK, n.ssid) }
        if (!act("joining the network") { m.connect(c, config, it) }) return -1
        if (formed(m, c, link, false, end) == null) {
            act("giving up on the network") { m.cancelConnect(c, it) }
            return -1
        }
        return connect(link, null, n.gateway, port, end)
    }

    /** An ordinary hotspot. Android asks the person first. */
    private fun joinHotspot(ctx: Context, link: QuickShareLink, n: QuickShareNetwork, port: Int, end: Long): Int {
        val cm = ctx.getSystemService(ConnectivityManager::class.java)
        val request = NetworkRequest.Builder()
            .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
            .removeCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
            .setNetworkSpecifier(WifiNetworkSpecifier.Builder().setSsid(n.ssid).setWpa2Passphrase(n.password).build())
            .build()
        val left = end - SystemClock.elapsedRealtime()
        val network = ask<Network>(left) { tell ->
            val callback = object : ConnectivityManager.NetworkCallback() {
                override fun onAvailable(network: Network) = tell(network)
                override fun onUnavailable() = tell(null)
            }
            synchronized(lock) { hotspot = callback }
            cm.requestNetwork(request, callback, left.toInt().coerceAtLeast(1))
        } ?: return -1
        return connect(link, network, n.gateway, port, end)
    }

    /** The address may take a moment after joining. */
    private fun connect(link: QuickShareLink, network: Network?, host: String, port: Int, end: Long): Int {
        while (SystemClock.elapsedRealtime() < end && !link.closed) {
            val s = Socket()
            try {
                network?.bindSocket(s)
                s.connect(InetSocketAddress(host, port), 2_000)
                val fd = ParcelFileDescriptor.fromSocket(s).detachFd()
                synchronized(lock) { sockets += s }
                return fd
            } catch (_: IOException) {
                runCatching { s.close() }
                Thread.sleep(300)
            }
        }
        return -1
    }

    fun leave(ctx: Context, link: QuickShareLink) {
        synchronized(lock) {
            if (owner !== link) return
            sockets.forEach { runCatching { it.close() } }
            sockets.clear()
            hotspot?.let { runCatching { ctx.getSystemService(ConnectivityManager::class.java).unregisterNetworkCallback(it) } }
            hotspot = null
        }
        try {
            removeOurs(ctx)
        } finally {
            synchronized(lock) {
                owner = null
                active = false
            }
        }
    }

    /** At the start of the app: a network left behind when it was killed halfway. */
    fun cleanUp(ctx: Context) {
        if (Build.VERSION.SDK_INT >= 29 && !active && prefs(ctx).contains(KEY_NETWORK)) {
            runCatching { removeOurs(ctx) }.onFailure { Log.w(TAG, "clean-up failed", it) }
        }
    }

    private fun removeOurs(ctx: Context) {
        val ours = prefs(ctx).getString(KEY_NETWORK, null) ?: return
        val m = manager(ctx) ?: return
        val c = channel(ctx) ?: return
        if (group(m, c)?.networkName == ours) act("removing the network") { m.removeGroup(c, it) }
        prefs(ctx).edit(commit = true) { remove(KEY_NETWORK) }
    }
}
