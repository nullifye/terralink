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
import android.os.Process
import android.util.Log
import androidx.annotation.RequiresApi
import my.rfhn.app.terralink.service.KeepAwake
import uniffi.terralink_core.LinkDelegate
import java.io.IOException
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CountDownLatch
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.ScheduledFuture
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
 *
 * Calls ride the same links: voice frames have their own short queue, written ahead of other
 * frames, and a link carrying a call asks for a fast connection interval.
 *
 * Windows opens no L2CAP channels, so links to PCs go through GATT instead: see [PcLink].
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
        /** Voice frames queued per link; older ones are dropped, so delay stays about 60 ms. */
        private const val VOICE_QUEUE = 3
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

    /** What carries a link's bytes. Reading and writing block. */
    interface Pipe {
        /** Frames are put together up to this size before writing (0 = each on its own). */
        val room: Int
        /** Null when the link has ended. */
        fun read(): ByteArray?
        /** Throws an IOException when the link has ended. */
        fun write(data: ByteArray)
        fun close()
    }

    private class Channel(val socket: BluetoothSocket) : Pipe {
        private val buf = ByteArray(READ_BUFFER)
        override val room get() = 0
        override fun read(): ByteArray? {
            val n = socket.inputStream.read(buf)
            return if (n < 0) null else buf.copyOf(n)
        }
        override fun write(data: ByteArray) {
            socket.outputStream.write(data)
            socket.outputStream.flush()
        }
        override fun close() = socket.close()
    }

    private inner class Link(val id: Int, val pipe: Pipe, val le: LeConnection?) {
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
        /** Guards both write queues; the writer thread waits on it. */
        private val lock = Object()
        private val voice = ArrayDeque<ByteArray>()
        private val frames = ArrayDeque<ByteArray>()
        /** A call uses this link: its threads run at audio priority. */
        @Volatile var realtime = false
        /** A GATT connection opened only to ask for a fast connection interval during a call. */
        @Volatile var priorityLe: LeConnection? = null

        private fun applyPriority(current: Boolean): Boolean {
            if (realtime != current) {
                runCatching {
                    Process.setThreadPriority(
                        if (realtime) Process.THREAD_PRIORITY_URGENT_AUDIO else Process.THREAD_PRIORITY_DEFAULT,
                    )
                }
            }
            return realtime
        }

        fun startReader() {
            Thread({
                var prio = false
                try {
                    while (!closed.get()) {
                        val data = pipe.read() ?: break
                        prio = applyPriority(prio)
                        if (data.isNotEmpty()) {
                            KeepAwake.burst() // time to answer before the phone sleeps again
                            uniffi.terralink_core.linkData(id.toUInt(), data)
                        }
                    }
                } catch (_: IOException) {
                }
                close(notifyCore = true)
            }, "tl-ble-r$id").apply { isDaemon = true }.start()
        }

        /** Writes whole frames, voice first, until the link closes. */
        fun startWriter() {
            Thread({
                var prio = false
                try {
                    while (true) {
                        val data = synchronized(lock) {
                            while (!closed.get() && voice.isEmpty() && frames.isEmpty()) lock.wait()
                            if (closed.get()) null else nextFrames()
                        } ?: break
                        prio = applyPriority(prio)
                        pipe.write(data)
                    }
                } catch (_: IOException) {
                    close(notifyCore = true)
                } catch (_: InterruptedException) {
                }
            }, "tl-ble-w$id").apply { isDaemon = true }.start()
        }

        /** What to write next, with the lock held: voice first, and as many whole frames as fit. */
        private fun nextFrames(): ByteArray {
            val from = if (voice.isEmpty()) frames else voice
            var out = from.removeFirst()
            while (from.isNotEmpty() && out.size + from.first().size <= pipe.room) out += from.removeFirst()
            return out
        }

        fun send(data: ByteArray): Boolean = synchronized(lock) {
            if (closed.get() || frames.size >= WRITE_QUEUE) return false
            frames.addLast(data)
            lock.notify()
            true
        }

        /** Queues a voice frame; false when it pushed out an older one (the link is too slow). */
        fun sendVoice(data: ByteArray): Boolean = synchronized(lock) {
            if (closed.get()) return false
            val full = voice.size >= VOICE_QUEUE
            if (full) voice.removeFirst()
            voice.addLast(data)
            lock.notify()
            !full
        }

        fun close(notifyCore: Boolean) {
            if (!closed.compareAndSet(false, true)) return
            links.remove(id)
            reading?.cancel(false)
            synchronized(lock) {
                voice.clear()
                frames.clear()
                lock.notifyAll()
            }
            runCatching { pipe.close() }
            closeGatt(le?.gatt)
            closeGatt(priorityLe?.gatt)
            priorityLe = null
            if (notifyCore) uniffi.terralink_core.linkClosed(id.toUInt())
        }
    }

    // ------------------------------------------------------------ LinkDelegate (core thread)

    override fun sendFrame(linkId: UInt, data: ByteArray): Boolean =
        links[linkId.toInt()]?.send(data) ?: false

    override fun sendVoice(linkId: UInt, data: ByteArray): Boolean =
        links[linkId.toInt()]?.sendVoice(data) ?: false

    override fun closeLink(linkId: UInt) {
        links[linkId.toInt()]?.close(notifyCore = false)
    }

    /**
     * A call starts or stops using a link: ask for a fast connection interval (or the normal one
     * back). A link we dialled with an LE connection asks on it; others open one to the peer,
     * which also tells whether the link runs on Long Range.
     */
    @SuppressLint("MissingPermission")
    override fun linkRealtime(linkId: UInt, realtime: Boolean) {
        val link = links[linkId.toInt()] ?: return
        link.realtime = realtime
        val pipe = link.pipe
        if (pipe is PcLink) {
            pipe.setFast(realtime)
            return
        }
        val own = link.le
        if (own != null) {
            runCatching {
                own.gatt.requestConnectionPriority(
                    if (realtime) BluetoothGatt.CONNECTION_PRIORITY_HIGH
                    else BluetoothGatt.CONNECTION_PRIORITY_BALANCED,
                )
            }
            return
        }
        if (!realtime) {
            val le = link.priorityLe
            link.priorityLe = null
            if (le != null) runCatching {
                le.gatt.requestConnectionPriority(BluetoothGatt.CONNECTION_PRIORITY_BALANCED)
            }
            closeGatt(le?.gatt)
            return
        }
        if (link.priorityLe != null || pipe !is Channel) return
        val le = LeConnection("link $linkId", onCoded = false, linkId = linkId.toInt(), highPriority = true)
        val gatt = runCatching {
            pipe.socket.remoteDevice.connectGatt(context, false, le, BluetoothDevice.TRANSPORT_LE)
        }.getOrNull() ?: return
        le.gatt = gatt
        if (link.closed.get() || !link.realtime) {
            closeGatt(gatt)
        } else {
            link.priorityLe = le
        }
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
                register(Channel(socket), outgoing = false, le = null)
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

    private fun register(pipe: Pipe, outgoing: Boolean, le: LeConnection?) {
        val id = nextId.getAndIncrement()
        val link = Link(id, pipe, le)
        links[id] = link
        // The core must know the link before any bytes arrive from it.
        uniffi.terralink_core.linkOpened(id.toUInt(), outgoing)
        if (links.containsKey(id)) {
            link.startWriter()
            link.startReader()
            link.startTuning()
            le?.attach(id)
        }
    }

    // ------------------------------------------------------------ client

    /**
     * A TerraLink advert with a PSM, or of a PC that takes links, was seen: connect if the core
     * wants a link to that peer.
     */
    @SuppressLint("MissingPermission")
    fun onSighting(
        prefix: String, device: BluetoothDevice, psm: Int, bothHaveIp: Boolean, coded: Boolean = false, pc: Boolean = false,
    ) {
        if ((psm <= 0 && !pc) || !running || prefix in dialing) return
        if (coded) longRangePeers.add(prefix)
        val now = System.currentTimeMillis()
        val s = sightings.getOrPut(prefix) { longArrayOf(now, 0L) }
        if (now - s[1] < RETRY_MS) return
        // A PC never dials: no need to let it go first.
        if (!pc && ownPrefix > prefix && now - s[0] < DEFER_MS) return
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
                    if (pc) {
                        Log.i(TAG, "dialing the PC $prefix")
                        val link = PcLink.open(context, device) ?: throw IOException("no link service")
                        if (running) register(link, outgoing = true, le = null) else link.close()
                        return@execute
                    }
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
                        register(Channel(socket), outgoing = true, le = le)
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
    private inner class LeConnection(
        val prefix: String,
        onCoded: Boolean,
        /** The link it carries, once registered (0 before). */
        @Volatile private var linkId: Int = 0,
        /** Opened for a call: ask for a fast connection interval as soon as it is up. */
        private val highPriority: Boolean = false,
    ) : BluetoothGattCallback() {
        lateinit var gatt: BluetoothGatt
        val up = CountDownLatch(1)
        @Volatile var onRssi: ((Int) -> Unit)? = null
        @Volatile private var coded = onCoded

        /** The link is registered: from now on PHY changes reach the core. */
        fun attach(id: Int) {
            linkId = id
            report()
        }

        /** Tells the core whether the link runs on Long Range, so calls send less. */
        private fun report() {
            val id = linkId
            if (id != 0) uniffi.terralink_core.setLinkSlow(id.toUInt(), coded)
        }
        /** A switch was asked for and hasn't been confirmed yet. */
        @Volatile private var switching = false
        private var weak = 0
        private var strong = 0

        override fun onConnectionStateChange(g: BluetoothGatt, status: Int, newState: Int) {
            if (newState == BluetoothProfile.STATE_CONNECTED) {
                up.countDown()
                if (highPriority) {
                    runCatching {
                        g.requestConnectionPriority(BluetoothGatt.CONNECTION_PRIORITY_HIGH)
                        g.readPhy()
                    }
                }
            }
        }

        override fun onPhyUpdate(g: BluetoothGatt, txPhy: Int, rxPhy: Int, status: Int) {
            switching = false
            if (status == BluetoothGatt.GATT_SUCCESS) coded = txPhy == BluetoothDevice.PHY_LE_CODED
            Log.i(TAG, "link to $prefix now ${if (coded) "Long Range" else "normal Bluetooth"} (tx=$txPhy rx=$rxPhy)")
            report()
        }

        override fun onPhyRead(g: BluetoothGatt, txPhy: Int, rxPhy: Int, status: Int) {
            if (status == BluetoothGatt.GATT_SUCCESS) coded = txPhy == BluetoothDevice.PHY_LE_CODED
            report()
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
