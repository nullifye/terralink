package my.rfhn.app.terralink.ble

import android.annotation.SuppressLint
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothGatt
import android.bluetooth.BluetoothGattCallback
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothProfile
import android.bluetooth.BluetoothServerSocket
import android.bluetooth.BluetoothSocket
import android.content.Context
import android.os.Build
import android.util.Log
import androidx.annotation.RequiresApi
import uniffi.terralink_core.LinkDelegate
import java.io.IOException
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CountDownLatch
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

/**
 * Bluetooth-only messaging: BLE L2CAP channels (Android 10+) that carry the core's frames when
 * no IP path reaches a peer. This class only moves bytes; the core frames, identifies, encrypts
 * and routes. The listening channel's PSM goes into the BLE advert so peers can connect without
 * pairing; a link is opened only when the core says IP doesn't reach that peer.
 *
 * A peer seen over Bluetooth Long Range (LE Coded PHY) is dialled over Coded PHY: a GATT
 * connection on Coded PHY comes up first and the L2CAP channel rides on it; it stays open as long
 * as the link. Peers known to have Long Range get that GATT connection even when dialled on
 * normal Bluetooth, so the link can switch: to Long Range when the signal weakens, back to normal
 * (faster) Bluetooth when it is strong again.
 */
@RequiresApi(Build.VERSION_CODES.Q)
class BleLinks(
    private val context: Context,
    /** The listening PSM changed (0 = not listening). */
    private val onPsm: (Int) -> Unit,
) : LinkDelegate {
    companion object {
        private const val TAG = "TerraLinkBleLinks"
        /** Frames queued per link before more are dropped (the outbox retries messages). */
        private const val WRITE_QUEUE = 64
        private const val RETRY_MS = 30_000L
        /** The side with the higher PeerID prefix waits this long, so usually only one side dials. */
        private const val DEFER_MS = 8_000L
        /** When both sides have an IP, Wi-Fi usually connects them within a beacon: give it time. */
        private const val IP_GRACE_MS = 30_000L
        private const val READ_BUFFER = 4096
        private const val CODED_CONNECT_MS = 15_000L
        /** How often a switchable link's signal is read. */
        private const val RSSI_EVERY_MS = 5_000L
        /** At or below this, normal Bluetooth is about to fail: switch to Long Range… */
        private const val WEAK_DBM = -85
        /** …after this many readings in a row. */
        private const val WEAK_READINGS = 2
        /** At or above this on Long Range, normal Bluetooth works again: switch back… */
        private const val STRONG_DBM = -70
        /** …after this many readings in a row (slower, so a link doesn't flap). */
        private const val STRONG_READINGS = 3

        val supported get() = Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q

        /** Link ids stay unique for the life of the process, across service restarts. */
        private val nextId = AtomicInteger(1)
    }

    private val adapter = (context.getSystemService(Context.BLUETOOTH_SERVICE) as? BluetoothManager)?.adapter
    private val links = ConcurrentHashMap<Int, Link>()
    /** PeerID prefix → (first sighting, last attempt). */
    private val sightings = ConcurrentHashMap<String, LongArray>()
    private val dialing = ConcurrentHashMap.newKeySet<String>()
    /** PeerID prefixes seen on Long Range: they can switch PHY. */
    private val longRangePeers = ConcurrentHashMap.newKeySet<String>()
    /** Reads switchable links' signal. */
    private val tuner: ScheduledExecutorService = Executors.newSingleThreadScheduledExecutor { r ->
        Thread(r, "tl-ble-phy").apply { isDaemon = true }
    }
    private val dialer: ExecutorService = Executors.newFixedThreadPool(2) { r ->
        Thread(r, "tl-ble-dial").apply { isDaemon = true }
    }
    @Volatile private var server: BluetoothServerSocket? = null
    /** Bluetooth is on and the service runs. Dialling out works even if listening failed. */
    @Volatile private var running = false
    @Volatile var ownPrefix: String = ""

    private inner class Link(val id: Int, val socket: BluetoothSocket, val le: LeConnection?) {
        val closed = AtomicBoolean(false)
        private var reading: ScheduledFuture<*>? = null

        /** Reads the signal every few seconds while the link lasts (switchable links only). */
        @SuppressLint("MissingPermission")
        fun startTuning() {
            val le = le ?: return
            le.onRssi = { rssi -> le.tune(rssi) }
            reading = runCatching {
                tuner.scheduleWithFixedDelay(
                    { if (!closed.get()) runCatching { le.gatt.readRemoteRssi() } },
                    RSSI_EVERY_MS, RSSI_EVERY_MS, TimeUnit.MILLISECONDS,
                )
            }.getOrNull()
        }
        val writer = ThreadPoolExecutor(
            1, 1, 30, TimeUnit.SECONDS, LinkedBlockingQueue(WRITE_QUEUE),
        ) { r -> Thread(r, "tl-ble-w$id").apply { isDaemon = true } }.apply { allowCoreThreadTimeOut(true) }

        fun startReader() {
            Thread({
                val buf = ByteArray(READ_BUFFER)
                try {
                    val input = socket.inputStream
                    while (!closed.get()) {
                        val n = input.read(buf)
                        if (n < 0) break
                        if (n > 0) uniffi.terralink_core.linkData(id.toUInt(), buf.copyOf(n))
                    }
                } catch (_: IOException) {
                }
                close(notifyCore = true)
            }, "tl-ble-r$id").apply { isDaemon = true }.start()
        }

        fun send(data: ByteArray): Boolean = try {
            writer.execute {
                try {
                    socket.outputStream.write(data)
                    socket.outputStream.flush()
                } catch (_: IOException) {
                    close(notifyCore = true)
                }
            }
            true
        } catch (_: RejectedExecutionException) {
            false
        }

        fun close(notifyCore: Boolean) {
            if (!closed.compareAndSet(false, true)) return
            links.remove(id)
            reading?.cancel(false)
            writer.shutdownNow()
            runCatching { socket.close() }
            closeGatt(le?.gatt)
            if (notifyCore) uniffi.terralink_core.linkClosed(id.toUInt())
        }
    }

    // ------------------------------------------------------------ LinkDelegate (core thread)

    override fun sendFrame(linkId: UInt, data: ByteArray): Boolean =
        links[linkId.toInt()]?.send(data) ?: false

    override fun closeLink(linkId: UInt) {
        links[linkId.toInt()]?.close(notifyCore = false)
    }

    // ------------------------------------------------------------ server

    /** Opens the listening channel (Bluetooth just came on, or the service started). */
    @SuppressLint("MissingPermission")
    @Synchronized
    fun start() {
        if (server != null) return
        val adapter = adapter ?: return
        if (!adapter.isEnabled) return
        running = true
        val s = try {
            adapter.listenUsingInsecureL2capChannel()
        } catch (e: IOException) {
            Log.w(TAG, "listen failed", e)
            return
        } catch (e: SecurityException) {
            Log.w(TAG, "BLUETOOTH_CONNECT missing", e)
            return
        }
        server = s
        Log.i(TAG, "listening on PSM ${s.psm}")
        onPsm(s.psm)
        Thread({
            while (server === s) {
                val socket = try {
                    s.accept()
                } catch (_: IOException) {
                    break
                }
                Log.i(TAG, "incoming Bluetooth link open")
                register(socket, outgoing = false, le = null)
            }
        }, "tl-ble-accept").apply { isDaemon = true }.start()
    }

    /** Closes the listener and every link (Bluetooth went off, or the service stops). */
    @Synchronized
    fun stop() {
        running = false
        val s = server
        server = null
        runCatching { s?.close() }
        if (s != null) onPsm(0)
        links.values.toList().forEach { it.close(notifyCore = true) }
        dialing.clear()
    }

    fun shutdown() {
        stop()
        dialer.shutdownNow()
        tuner.shutdownNow()
    }

    private fun register(socket: BluetoothSocket, outgoing: Boolean, le: LeConnection?) {
        val id = nextId.getAndIncrement()
        val link = Link(id, socket, le)
        links[id] = link
        // The core must know the link before any bytes arrive from it.
        uniffi.terralink_core.linkOpened(id.toUInt(), outgoing)
        if (links.containsKey(id)) {
            link.startReader()
            link.startTuning()
        }
    }

    // ------------------------------------------------------------ client

    /** A TerraLink advert with a PSM was seen: connect if the core wants a link to that peer. */
    @SuppressLint("MissingPermission")
    fun onSighting(prefix: String, device: BluetoothDevice, psm: Int, bothHaveIp: Boolean, coded: Boolean = false) {
        if (psm <= 0 || !running || prefix in dialing) return
        if (coded) longRangePeers.add(prefix)
        val now = System.currentTimeMillis()
        val s = sightings.getOrPut(prefix) { longArrayOf(now, 0L) }
        if (now - s[1] < RETRY_MS) return
        if (ownPrefix > prefix && now - s[0] < DEFER_MS) return
        if (bothHaveIp && now - s[0] < IP_GRACE_MS) return
        if (!uniffi.terralink_core.linkWanted(prefix)) {
            // Reachable already: count the peer as new when it is next wanted.
            s[0] = now
            return
        }
        s[1] = now
        if (!dialing.add(prefix)) return
        try {
            dialer.execute {
                var le: LeConnection? = null
                try {
                    Log.i(TAG, "dialing $prefix on PSM $psm${if (coded) " over Long Range" else ""}")
                    // Peers with Long Range get an LE connection we can switch PHY on.
                    if (coded || prefix in longRangePeers) {
                        le = connectLe(device, prefix, coded)
                        if (le == null) Log.i(TAG, "LE connection to $prefix failed; plain L2CAP")
                    }
                    val socket = device.createInsecureL2capChannel(psm)
                    socket.connect()
                    Log.i(TAG, "outgoing Bluetooth link to $prefix open")
                    if (!running) {
                        socket.close()
                        closeGatt(le?.gatt)
                    } else {
                        register(socket, outgoing = true, le = le)
                    }
                    le = null
                } catch (e: IOException) {
                    Log.i(TAG, "connect to $prefix failed: ${e.message}")
                } catch (e: SecurityException) {
                    Log.w(TAG, "BLUETOOTH_CONNECT missing", e)
                } finally {
                    closeGatt(le?.gatt)
                    dialing.remove(prefix)
                }
            }
        } catch (_: RejectedExecutionException) {
            dialing.remove(prefix)
        }
    }

    /**
     * An LE connection under a link, with its PHY: Long Range (Coded) or normal (1M). It switches
     * to Long Range when the signal stays weak and back when it stays strong.
     */
    private inner class LeConnection(val prefix: String, onCoded: Boolean) : BluetoothGattCallback() {
        lateinit var gatt: BluetoothGatt
        val up = CountDownLatch(1)
        @Volatile var onRssi: ((Int) -> Unit)? = null
        @Volatile private var coded = onCoded
        /** A switch was asked for and hasn't been confirmed yet. */
        @Volatile private var switching = false
        private var weak = 0
        private var strong = 0

        override fun onConnectionStateChange(g: BluetoothGatt, status: Int, newState: Int) {
            if (newState == BluetoothProfile.STATE_CONNECTED) up.countDown()
        }

        override fun onPhyUpdate(g: BluetoothGatt, txPhy: Int, rxPhy: Int, status: Int) {
            switching = false
            if (status == BluetoothGatt.GATT_SUCCESS) coded = txPhy == BluetoothDevice.PHY_LE_CODED
            Log.i(TAG, "link to $prefix now ${if (coded) "Long Range" else "normal Bluetooth"} (tx=$txPhy rx=$rxPhy)")
        }

        override fun onPhyRead(g: BluetoothGatt, txPhy: Int, rxPhy: Int, status: Int) {
            if (status == BluetoothGatt.GATT_SUCCESS) coded = txPhy == BluetoothDevice.PHY_LE_CODED
        }

        override fun onReadRemoteRssi(g: BluetoothGatt, rssi: Int, status: Int) {
            if (status == BluetoothGatt.GATT_SUCCESS) onRssi?.invoke(rssi)
        }

        /** A signal reading (tuner thread): reports it and switches PHY when it calls for it. */
        @SuppressLint("MissingPermission")
        fun tune(rssi: Int) {
            uniffi.terralink_core.updatePeerRssi(prefix, rssi.coerceIn(-127, 20).toShort())
            if (switching) return
            if (!coded) {
                weak = if (rssi <= WEAK_DBM) weak + 1 else 0
                if (weak >= WEAK_READINGS) {
                    weak = 0
                    switching = true
                    Log.i(TAG, "signal to $prefix weak ($rssi dBm): switching to Long Range")
                    runCatching {
                        gatt.setPreferredPhy(
                            BluetoothDevice.PHY_LE_CODED_MASK, BluetoothDevice.PHY_LE_CODED_MASK,
                            BluetoothDevice.PHY_OPTION_S8,
                        )
                    }.onFailure { switching = false }
                }
            } else {
                strong = if (rssi >= STRONG_DBM) strong + 1 else 0
                if (strong >= STRONG_READINGS) {
                    strong = 0
                    switching = true
                    Log.i(TAG, "signal to $prefix strong ($rssi dBm): back to normal Bluetooth")
                    runCatching {
                        gatt.setPreferredPhy(
                            BluetoothDevice.PHY_LE_1M_MASK, BluetoothDevice.PHY_LE_1M_MASK,
                            BluetoothDevice.PHY_OPTION_NO_PREFERRED,
                        )
                    }.onFailure { switching = false }
                }
            }
        }
    }

    /**
     * Brings up an LE connection (blocking, dialer thread): on Long Range or normal Bluetooth,
     * whichever the radio finds first when `coded`, else normal. Null when it fails.
     */
    @SuppressLint("MissingPermission")
    private fun connectLe(device: BluetoothDevice, prefix: String, coded: Boolean): LeConnection? {
        val le = LeConnection(prefix, onCoded = false)
        val phys = if (coded) BluetoothDevice.PHY_LE_1M_MASK or BluetoothDevice.PHY_LE_CODED_MASK
        else BluetoothDevice.PHY_LE_1M_MASK
        le.gatt = device.connectGatt(context, false, le, BluetoothDevice.TRANSPORT_LE, phys) ?: return null
        if (!le.up.await(CODED_CONNECT_MS, TimeUnit.MILLISECONDS)) {
            closeGatt(le.gatt)
            return null
        }
        runCatching { le.gatt.readPhy() }
        return le
    }

    @SuppressLint("MissingPermission")
    private fun closeGatt(gatt: BluetoothGatt?) {
        if (gatt == null) return
        runCatching {
            gatt.disconnect()
            gatt.close()
        }
    }
}
