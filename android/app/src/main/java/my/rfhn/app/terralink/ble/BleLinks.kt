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
 * as the link.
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

        val supported get() = Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q

        /** Link ids stay unique for the life of the process, across service restarts. */
        private val nextId = AtomicInteger(1)
    }

    private val adapter = (context.getSystemService(Context.BLUETOOTH_SERVICE) as? BluetoothManager)?.adapter
    private val links = ConcurrentHashMap<Int, Link>()
    /** PeerID prefix → (first sighting, last attempt). */
    private val sightings = ConcurrentHashMap<String, LongArray>()
    private val dialing = ConcurrentHashMap.newKeySet<String>()
    private val dialer: ExecutorService = Executors.newFixedThreadPool(2) { r ->
        Thread(r, "tl-ble-dial").apply { isDaemon = true }
    }
    @Volatile private var server: BluetoothServerSocket? = null
    /** Bluetooth is on and the service runs. Dialling out works even if listening failed. */
    @Volatile private var running = false
    @Volatile var ownPrefix: String = ""

    private inner class Link(val id: Int, val socket: BluetoothSocket, val gatt: BluetoothGatt?) {
        val closed = AtomicBoolean(false)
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
            writer.shutdownNow()
            runCatching { socket.close() }
            closeGatt(gatt)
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
                register(socket, outgoing = false, gatt = null)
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
    }

    private fun register(socket: BluetoothSocket, outgoing: Boolean, gatt: BluetoothGatt?) {
        val id = nextId.getAndIncrement()
        val link = Link(id, socket, gatt)
        links[id] = link
        // The core must know the link before any bytes arrive from it.
        uniffi.terralink_core.linkOpened(id.toUInt(), outgoing)
        if (links.containsKey(id)) link.startReader()
    }

    // ------------------------------------------------------------ client

    /** A TerraLink advert with a PSM was seen: connect if the core wants a link to that peer. */
    @SuppressLint("MissingPermission")
    fun onSighting(prefix: String, device: BluetoothDevice, psm: Int, bothHaveIp: Boolean, coded: Boolean = false) {
        if (psm <= 0 || !running || prefix in dialing) return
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
                var gatt: BluetoothGatt? = null
                try {
                    Log.i(TAG, "dialing $prefix on PSM $psm${if (coded) " over Long Range" else ""}")
                    if (coded) {
                        gatt = connectCoded(device)
                        if (gatt == null) Log.i(TAG, "Long Range connection to $prefix failed; trying 1M")
                    }
                    val socket = device.createInsecureL2capChannel(psm)
                    socket.connect()
                    Log.i(TAG, "outgoing Bluetooth link to $prefix open")
                    if (!running) {
                        socket.close()
                        closeGatt(gatt)
                    } else {
                        register(socket, outgoing = true, gatt = gatt)
                    }
                    gatt = null
                } catch (e: IOException) {
                    Log.i(TAG, "connect to $prefix failed: ${e.message}")
                } catch (e: SecurityException) {
                    Log.w(TAG, "BLUETOOTH_CONNECT missing", e)
                } finally {
                    closeGatt(gatt)
                    dialing.remove(prefix)
                }
            }
        } catch (_: RejectedExecutionException) {
            dialing.remove(prefix)
        }
    }

    /** Brings up an LE connection on Coded PHY (blocking, dialer thread). Null when it fails. */
    @SuppressLint("MissingPermission")
    private fun connectCoded(device: BluetoothDevice): BluetoothGatt? {
        val up = CountDownLatch(1)
        val cb = object : BluetoothGattCallback() {
            override fun onConnectionStateChange(g: BluetoothGatt, status: Int, newState: Int) {
                if (newState == BluetoothProfile.STATE_CONNECTED) up.countDown()
            }
            override fun onPhyUpdate(g: BluetoothGatt, txPhy: Int, rxPhy: Int, status: Int) {
                Log.i(TAG, "link PHY tx=$txPhy rx=$rxPhy")
            }
        }
        val gatt = device.connectGatt(
            context, false, cb, BluetoothDevice.TRANSPORT_LE,
            BluetoothDevice.PHY_LE_1M_MASK or BluetoothDevice.PHY_LE_CODED_MASK,
        ) ?: return null
        if (!up.await(CODED_CONNECT_MS, TimeUnit.MILLISECONDS)) {
            closeGatt(gatt)
            return null
        }
        return gatt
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
