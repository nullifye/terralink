package my.rfhn.app.terralink.ble

import android.annotation.SuppressLint
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothGatt
import android.bluetooth.BluetoothGattCallback
import android.bluetooth.BluetoothGattCharacteristic
import android.bluetooth.BluetoothGattDescriptor
import android.bluetooth.BluetoothProfile
import android.bluetooth.BluetoothStatusCodes
import android.content.Context
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.Log
import uniffi.terralink_core.LinkPacket
import uniffi.terralink_core.LinkPackets
import uniffi.terralink_core.linkAnswerUuid
import uniffi.terralink_core.linkServiceUuid
import uniffi.terralink_core.linkWriteUuid
import java.io.IOException
import java.util.UUID
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

/**
 * A link to a PC. Windows gives apps no L2CAP channels, so this phone connects to the PC's GATT
 * service, writes to one characteristic and is answered on another. Each packet is confirmed
 * before the next one goes, and [LinkPackets] notices if one is lost.
 */
@SuppressLint("MissingPermission")
class PcLink private constructor() : BleLinks.Pipe {
    companion object {
        private const val TAG = "TerraLinkBleLinks"
        private const val ASK_MTU = 517
        private const val DEFAULT_MTU = 23
        private const val CONNECT_MS = 15_000L
        private const val ANSWER_MS = 10_000L
        private const val CLOSE_MS = 2_000L
        private const val REPORT_MS = 30_000L
        /** This much within [BUSY_MS] is more than messages: ask for a fast connection… */
        private const val BUSY_BYTES = 1_000
        private const val BUSY_MS = 2_000L
        /** …until the link has been less busy for this long. */
        private const val CALM_MS = 5_000L
        private val CCCD: UUID = UUID.fromString("00002902-0000-1000-8000-00805f9b34fb")

        /** Connects (blocking). Null if the PC can't be reached or has no such service. */
        fun open(context: Context, device: BluetoothDevice): PcLink? {
            val link = PcLink()
            val ok = runCatching { link.connect(context, device) }.getOrElse {
                Log.i(TAG, "PC link failed: ${it.message}")
                false
            }
            if (ok) return link
            link.close()
            return null
        }
    }

    private enum class Kind { CONNECTED, MTU, SERVICES, DESCRIPTOR, WRITE, GONE }
    private class Done(val kind: Kind, val status: Int, val number: Int = 0)

    private val packets = LinkPackets()
    private val done = LinkedBlockingQueue<Done>()
    /** Packets from the PC; an empty one ends the link. */
    private val inbox = LinkedBlockingQueue<ByteArray>()
    @Volatile private var gatt: BluetoothGatt? = null
    @Volatile private var out: BluetoothGattCharacteristic? = null
    @Volatile private var gone = false
    /** The PC knows about this link. */
    @Volatile private var opened = false
    private val closing = AtomicBoolean(false)
    private var maxPacket = DEFAULT_MTU - 3

    private val answer: UUID = UUID.fromString(linkAnswerUuid())

    /** One packet byte is its number. */
    override val room get() = maxPacket - 1

    private val callback = object : BluetoothGattCallback() {
        override fun onConnectionStateChange(g: BluetoothGatt, status: Int, newState: Int) {
            when (newState) {
                BluetoothProfile.STATE_CONNECTED -> done.offer(Done(Kind.CONNECTED, status))
                BluetoothProfile.STATE_DISCONNECTED -> {
                    Log.i(TAG, "PC link: disconnected ($status)")
                    end()
                }
            }
        }

        override fun onMtuChanged(g: BluetoothGatt, mtu: Int, status: Int) {
            done.offer(Done(Kind.MTU, status, mtu))
        }

        override fun onServicesDiscovered(g: BluetoothGatt, status: Int) {
            done.offer(Done(Kind.SERVICES, status))
        }

        override fun onDescriptorWrite(g: BluetoothGatt, d: BluetoothGattDescriptor, status: Int) {
            done.offer(Done(Kind.DESCRIPTOR, status))
        }

        override fun onCharacteristicWrite(g: BluetoothGatt, c: BluetoothGattCharacteristic, status: Int) {
            done.offer(Done(Kind.WRITE, status))
        }

        override fun onCharacteristicChanged(g: BluetoothGatt, c: BluetoothGattCharacteristic, value: ByteArray) {
            if (c.uuid == answer) inbox.offer(value)
        }

        @Deprecated("Before Android 13")
        override fun onCharacteristicChanged(g: BluetoothGatt, c: BluetoothGattCharacteristic) {
            @Suppress("DEPRECATION") val value = c.value ?: return
            if (Build.VERSION.SDK_INT < 33 && c.uuid == answer) inbox.offer(value.copyOf())
        }
    }

    private fun end() {
        gone = true
        done.offer(Done(Kind.GONE, 0))
        inbox.offer(ByteArray(0))
    }

    /** The next event of `kind`. Null after `ms`, or if the connection ended. */
    private fun await(kind: Kind, ms: Long): Done? {
        val until = SystemClock.elapsedRealtime() + ms
        while (!gone) {
            val left = until - SystemClock.elapsedRealtime()
            if (left <= 0) return null
            val d = done.poll(left, TimeUnit.MILLISECONDS) ?: return null
            if (d.kind == kind) return d
        }
        return null
    }

    private fun succeeded(kind: Kind, ms: Long) = await(kind, ms)?.status == BluetoothGatt.GATT_SUCCESS

    private fun connect(context: Context, device: BluetoothDevice): Boolean {
        val g = device.connectGatt(context, false, callback, BluetoothDevice.TRANSPORT_LE) ?: return false
        gatt = g
        if (!succeeded(Kind.CONNECTED, CONNECT_MS)) return false
        if (g.requestMtu(ASK_MTU)) {
            await(Kind.MTU, 5_000)?.takeIf { it.status == BluetoothGatt.GATT_SUCCESS }?.let {
                maxPacket = (it.number - 3).coerceIn(20, 512)
            }
        }
        if (!g.discoverServices() || !succeeded(Kind.SERVICES, ANSWER_MS)) return false
        // Their own service stays while Quick Share pauses the PC's beacon; not every PC may have it.
        val own = g.getService(UUID.fromString(linkServiceUuid()))
        val service = own ?: g.getService(BleBeacon.SERVICE.uuid)
        val from = service?.getCharacteristic(answer)
        val d = from?.getDescriptor(CCCD)
        out = service?.getCharacteristic(UUID.fromString(linkWriteUuid()))
        if (from == null || d == null || out == null) {
            Log.i(TAG, "PC link: no service among ${g.services.map { it.uuid }}")
            return false
        }
        if (!g.setCharacteristicNotification(from, true)) return false
        val on = BluetoothGattDescriptor.ENABLE_INDICATION_VALUE
        val asked = if (Build.VERSION.SDK_INT >= 33) {
            g.writeDescriptor(d, on) == BluetoothStatusCodes.SUCCESS
        } else {
            @Suppress("DEPRECATION")
            d.value = on
            @Suppress("DEPRECATION")
            g.writeDescriptor(d)
        }
        if (!asked || !succeeded(Kind.DESCRIPTOR, ANSWER_MS)) return false
        Log.i(TAG, "PC link: packets of $maxPacket, ${if (own != null) "its own" else "the beacon's"} service")
        opened = send(packets.opening(maxPacket.toUInt()))
        return opened
    }

    /** Returns once the PC has it. */
    @Synchronized
    private fun send(packet: ByteArray, ms: Long = ANSWER_MS): Boolean {
        val g = gatt ?: return false
        val c = out ?: return false
        if (gone) return false
        // An answer that came too late for the last packet must not count for this one.
        done.removeAll { it.kind == Kind.WRITE }
        val type = BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT
        val asked = if (Build.VERSION.SDK_INT >= 33) {
            g.writeCharacteristic(c, packet, type) == BluetoothStatusCodes.SUCCESS
        } else {
            c.writeType = type
            @Suppress("DEPRECATION")
            c.value = packet
            @Suppress("DEPRECATION")
            g.writeCharacteristic(c)
        }
        return asked && succeeded(Kind.WRITE, ms)
    }

    override fun read(): ByteArray? {
        val packet = inbox.take()
        if (packet.isEmpty()) return null
        return when (val p = packets.read(packet)) {
            is LinkPacket.Data -> {
                moved(packet.size)
                p.bytes
            }
            is LinkPacket.Open -> ByteArray(0)
            is LinkPacket.Close -> {
                Log.i(TAG, "PC link: the PC closed it")
                null
            }
            is LinkPacket.Broken -> {
                Log.w(TAG, "PC link: a packet went missing")
                null
            }
        }
    }

    // How the link does, for the log.
    private var since = SystemClock.elapsedRealtime()
    private var count = 0
    private var bytes = 0
    private var total = 0L
    private var longest = 0L

    override fun write(data: ByteArray) {
        for (p in packets.cut(data, maxPacket.toUInt())) {
            val t = SystemClock.elapsedRealtime()
            if (closing.get()) throw IOException("closed")
            if (!send(p)) {
                Log.i(TAG, "PC link: not sent, ${if (gone) "the connection ended" else "the PC didn't confirm"}")
                throw IOException("the PC didn't confirm a packet")
            }
            val took = SystemClock.elapsedRealtime() - t
            moved(p.size)
            count++
            bytes += p.size
            total += took
            longest = maxOf(longest, took)
        }
        val now = SystemClock.elapsedRealtime()
        if (now - since >= REPORT_MS && count > 0) {
            Log.i(TAG, "PC link: sent $count packets, $bytes bytes in ${(now - since) / 1000} s; ${total / count} ms each, longest $longest ms")
            since = now
            count = 0
            bytes = 0
            total = 0
            longest = 0
        }
    }

    // Windows leaves the connection slow (about 250 ms per packet instead of 35), and only this
    // side can ask for better. Fast costs battery, so only while it is needed.
    private val handler = Handler(Looper.getMainLooper())
    private val calm = Runnable { speed { busy = false } }
    /** Its own lock: `send` holds the link's while it waits for the PC. */
    private val speedLock = Any()
    private var inCall = false
    private var busy = false
    private var fast = false
    private var windowStart = 0L
    private var windowBytes = 0

    /** Bytes went either way. */
    private fun moved(n: Int) = speed {
        val now = SystemClock.elapsedRealtime()
        if (now - windowStart > BUSY_MS) {
            windowStart = now
            windowBytes = 0
        }
        windowBytes += n
        if (windowBytes >= BUSY_BYTES) {
            busy = true
            handler.removeCallbacks(calm)
            handler.postDelayed(calm, CALM_MS)
        }
    }

    /** During a call: a short connection interval. */
    fun setFast(on: Boolean) = speed { inCall = on }

    private fun speed(change: () -> Unit) = synchronized(speedLock) {
        change()
        val on = inCall || busy
        if (on != fast) {
            fast = on
            runCatching {
                gatt?.requestConnectionPriority(
                    if (on) BluetoothGatt.CONNECTION_PRIORITY_HIGH else BluetoothGatt.CONNECTION_PRIORITY_BALANCED,
                )
            }
        }
    }

    /**
     * Tells the PC first: while Quick Share has its own connection to the same PC, the PC
     * wouldn't notice that this one ended.
     */
    override fun close() {
        if (!closing.compareAndSet(false, true)) return
        inbox.offer(ByteArray(0))
        if (gone || !opened) return disconnect()
        Thread({
            runCatching { send(packets.closing(), CLOSE_MS) }
            disconnect()
        }, "tl-ble-pc-close").apply { isDaemon = true }.start()
    }

    private fun disconnect() {
        val g = gatt
        gatt = null
        handler.removeCallbacks(calm)
        end()
        if (g == null) return
        runCatching { g.disconnect() }
        runCatching { g.close() }
    }
}
