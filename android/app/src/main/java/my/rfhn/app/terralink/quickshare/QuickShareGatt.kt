package my.rfhn.app.terralink.quickshare

import android.annotation.SuppressLint
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothGatt
import android.bluetooth.BluetoothGattCallback
import android.bluetooth.BluetoothGattCharacteristic
import android.bluetooth.BluetoothGattDescriptor
import android.bluetooth.BluetoothGattServer
import android.bluetooth.BluetoothGattServerCallback
import android.bluetooth.BluetoothGattService
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothProfile
import android.bluetooth.BluetoothStatusCodes
import android.content.Context
import android.os.Build
import android.os.SystemClock
import android.util.Log
import uniffi.terralink_core.QuickShare
import uniffi.terralink_core.QuickShareInbox
import java.io.ByteArrayOutputStream
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

/*
 * Quick Share through GATT, for devices that open no Bluetooth channel: Windows. This phone asks
 * and sends to a PC as a client (GattClient), and while it receives, PCs connect to its own service
 * (GattHost). The library makes a connection of the packets. Formats in quickshare/src/gatt.rs.
 */

private const val TAG = "QuickShare"

internal val QUICK_SHARE_SERVICE: UUID = UUID.fromString("0000fef3-0000-1000-8000-00805f9b34fb")
/** The connecting device writes here. */
private val WRITE: UUID = UUID.fromString("00000100-0004-1000-8000-001a11000101")
/** The other one answers here. */
private val INDICATE: UUID = UUID.fromString("00000100-0004-1000-8000-001a11000102")
/** The full announcement, for devices that only heard the short one. */
private val ADVERT: UUID = UUID.fromString("00000000-0000-3000-8000-000000000000")
private val CCCD: UUID = UUID.fromString("00002902-0000-1000-8000-00805f9b34fb")

private const val DEFAULT_MTU = 23
private const val ASK_MTU = 517

/** The largest packet for an MTU: GATT takes 3 bytes, and a characteristic holds 512. */
private fun packetSize(mtu: Int) = (mtu - 3).coerceIn(20, 512)

/** One connection to a device's Quick Share service. Every call blocks: never on the main thread. */
@SuppressLint("MissingPermission")
class GattClient(private val context: Context, private val device: BluetoothDevice) {
    private enum class Kind { CONNECTED, MTU, SERVICES, READ, WRITE, DESCRIPTOR, GONE }
    private class Done(val kind: Kind, val status: Int, val value: ByteArray? = null, val number: Int = 0)

    private val done = LinkedBlockingQueue<Done>()
    @Volatile private var gatt: BluetoothGatt? = null
    @Volatile private var inbox: QuickShareInbox? = null
    @Volatile private var gone = false
    @Volatile private var service: BluetoothGattService? = null
    private var mtu = DEFAULT_MTU

    private val callback = object : BluetoothGattCallback() {
        override fun onConnectionStateChange(g: BluetoothGatt, status: Int, newState: Int) {
            when (newState) {
                BluetoothProfile.STATE_CONNECTED -> done.offer(Done(Kind.CONNECTED, status))
                BluetoothProfile.STATE_DISCONNECTED -> {
                    gone = true
                    inbox?.end()
                    done.offer(Done(Kind.GONE, status))
                }
            }
        }

        override fun onMtuChanged(g: BluetoothGatt, mtu: Int, status: Int) {
            done.offer(Done(Kind.MTU, status, number = mtu))
        }

        override fun onServicesDiscovered(g: BluetoothGatt, status: Int) {
            done.offer(Done(Kind.SERVICES, status))
        }

        override fun onCharacteristicRead(g: BluetoothGatt, c: BluetoothGattCharacteristic, value: ByteArray, status: Int) {
            done.offer(Done(Kind.READ, status, value))
        }

        @Deprecated("Before Android 13")
        override fun onCharacteristicRead(g: BluetoothGatt, c: BluetoothGattCharacteristic, status: Int) {
            @Suppress("DEPRECATION") val value = c.value
            done.offer(Done(Kind.READ, status, value))
        }

        override fun onCharacteristicWrite(g: BluetoothGatt, c: BluetoothGattCharacteristic, status: Int) {
            done.offer(Done(Kind.WRITE, status))
        }

        override fun onDescriptorWrite(g: BluetoothGatt, d: BluetoothGattDescriptor, status: Int) {
            done.offer(Done(Kind.DESCRIPTOR, status))
        }

        override fun onCharacteristicChanged(g: BluetoothGatt, c: BluetoothGattCharacteristic, value: ByteArray) {
            if (c.uuid == INDICATE) inbox?.packet(value)
        }

        @Deprecated("Before Android 13")
        override fun onCharacteristicChanged(g: BluetoothGatt, c: BluetoothGattCharacteristic) {
            @Suppress("DEPRECATION") val value = c.value ?: return
            if (c.uuid == INDICATE) inbox?.packet(value)
        }
    }

    /** What the device did next, if it is `kind`. Null after `ms`, or if the connection ended. */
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

    /** Connects and finds the service. If that fails, it is closed. */
    fun open(): Boolean {
        val ok = runCatching { connect() }.getOrElse {
            Log.i(TAG, "GATT connection failed: ${it.message}")
            false
        }
        if (!ok) close()
        return ok
    }

    private fun connect(): Boolean {
        val g = device.connectGatt(context, false, callback, BluetoothDevice.TRANSPORT_LE) ?: return false
        gatt = g
        if (!succeeded(Kind.CONNECTED, 15_000)) return false
        // Larger packets: far fewer of them.
        if (g.requestMtu(ASK_MTU)) await(Kind.MTU, 5_000)?.takeIf { it.status == BluetoothGatt.GATT_SUCCESS }?.let { mtu = it.number }
        g.requestConnectionPriority(BluetoothGatt.CONNECTION_PRIORITY_HIGH)
        if (!g.discoverServices() || !succeeded(Kind.SERVICES, 10_000)) return false
        val all = g.services.filter { s ->
            s.uuid == QUICK_SHARE_SERVICE && s.getCharacteristic(WRITE) != null && s.getCharacteristic(INDICATE) != null
        }
        // An app's own service holds its announcement.
        service = all.firstOrNull { it.getCharacteristic(ADVERT) != null } ?: all.firstOrNull()
        if (service == null) Log.i(TAG, "no Quick Share service among ${g.services.map { it.uuid }}")
        return service != null
    }

    /** The full announcement, to give to the library. */
    fun readAdvert(): ByteArray? {
        val g = gatt ?: return null
        val c = service?.getCharacteristic(ADVERT) ?: return null
        if (!g.readCharacteristic(c)) return null
        return await(Kind.READ, 5_000)?.takeIf { it.status == BluetoothGatt.GATT_SUCCESS }?.value
    }

    /** Passes what the device answers to `inbox`. Returns the largest packet, 0 if it failed. */
    fun listen(inbox: QuickShareInbox): Int {
        val g = gatt ?: return 0
        val c = service?.getCharacteristic(INDICATE) ?: return 0
        val d = c.getDescriptor(CCCD) ?: return 0
        if (!g.setCharacteristicNotification(c, true)) return 0
        val on = BluetoothGattDescriptor.ENABLE_INDICATION_VALUE
        val asked = if (Build.VERSION.SDK_INT >= 33) {
            g.writeDescriptor(d, on) == BluetoothStatusCodes.SUCCESS
        } else {
            @Suppress("DEPRECATION")
            d.value = on
            @Suppress("DEPRECATION")
            g.writeDescriptor(d)
        }
        if (!asked || !succeeded(Kind.DESCRIPTOR, 5_000)) return 0
        // Only now: if this fails, a second try gets the same inbox.
        this.inbox = inbox
        return packetSize(mtu)
    }

    /** Returns once the device has it. */
    @Synchronized
    fun send(packet: ByteArray): Boolean {
        val g = gatt ?: return false
        val c = service?.getCharacteristic(WRITE) ?: return false
        if (gone) return false
        val type = BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT
        val asked = runCatching {
            if (Build.VERSION.SDK_INT >= 33) {
                g.writeCharacteristic(c, packet, type) == BluetoothStatusCodes.SUCCESS
            } else {
                c.writeType = type
                @Suppress("DEPRECATION")
                c.value = packet
                @Suppress("DEPRECATION")
                g.writeCharacteristic(c)
            }
        }.getOrDefault(false)
        return asked && succeeded(Kind.WRITE, 10_000)
    }

    fun close() {
        if (gone && gatt == null) return
        gone = true
        inbox?.end()
        // Wakes a `send` that is waiting.
        done.offer(Done(Kind.GONE, 0))
        gatt?.let { g ->
            runCatching { g.disconnect() }
            runCatching { g.close() }
        }
        gatt = null
    }
}

/**
 * This phone's own Quick Share service while it receives, for PCs. Phones use the channel instead.
 * Android's Quick Share has a service of its own; PCs tell them apart by the announcement. The
 * callbacks come on a thread of Android's.
 */
@SuppressLint("MissingPermission")
class GattHost(private val context: Context, private val share: () -> QuickShare) {
    private class Peer(val device: BluetoothDevice) {
        @Volatile var mtu = DEFAULT_MTU
        @Volatile var inbox: QuickShareInbox? = null
        /** A write that comes in parts. */
        val parts = ByteArrayOutputStream()
    }

    private val peers = ConcurrentHashMap<String, Peer>()
    /** One indication at a time: whether the last one arrived. */
    private val sent = LinkedBlockingQueue<Int>()
    private val indicate = BluetoothGattCharacteristic(
        INDICATE, BluetoothGattCharacteristic.PROPERTY_INDICATE, BluetoothGattCharacteristic.PERMISSION_READ,
    ).apply {
        addDescriptor(BluetoothGattDescriptor(CCCD, BluetoothGattDescriptor.PERMISSION_READ or BluetoothGattDescriptor.PERMISSION_WRITE))
    }
    @Volatile private var server: BluetoothGattServer? = null
    @Volatile private var advert = ByteArray(0)
    @Volatile private var retiring = false

    private fun peer(d: BluetoothDevice) = peers.getOrPut(d.address) { Peer(d) }

    /** Serves `full`, the announcement as others read it. False if this phone can't. */
    fun open(full: ByteArray): Boolean {
        advert = full
        val manager = context.getSystemService(BluetoothManager::class.java) ?: return false
        val s = runCatching { manager.openGattServer(context, callback) }.getOrNull() ?: return false
        val service = BluetoothGattService(QUICK_SHARE_SERVICE, BluetoothGattService.SERVICE_TYPE_PRIMARY).apply {
            addCharacteristic(BluetoothGattCharacteristic(ADVERT, BluetoothGattCharacteristic.PROPERTY_READ, BluetoothGattCharacteristic.PERMISSION_READ))
            addCharacteristic(BluetoothGattCharacteristic(WRITE, BluetoothGattCharacteristic.PROPERTY_WRITE, BluetoothGattCharacteristic.PERMISSION_WRITE))
            addCharacteristic(indicate)
        }
        if (!runCatching { s.addService(service) }.getOrDefault(false)) {
            runCatching { s.close() }
            return false
        }
        server = s
        return true
    }

    /** Nobody new finds it, but a transfer that is on Bluetooth goes on. It closes after that. */
    fun retire() {
        retiring = true
        if (peers.isEmpty()) shut()
    }

    private fun shut() {
        val s = server ?: return
        server = null
        runCatching { s.clearServices() }
        runCatching { s.close() }
    }

    private fun respond(d: BluetoothDevice, request: Int, status: Int, offset: Int = 0, value: ByteArray? = null) {
        runCatching { server?.sendResponse(d, request, status, offset, value) }
    }

    private val callback = object : BluetoothGattServerCallback() {
        override fun onConnectionStateChange(device: BluetoothDevice, status: Int, newState: Int) {
            if (newState != BluetoothProfile.STATE_DISCONNECTED) return
            peers.remove(device.address)?.inbox?.end()
            if (retiring && peers.isEmpty()) shut()
        }

        override fun onMtuChanged(device: BluetoothDevice, mtu: Int) {
            peer(device).mtu = mtu
        }

        override fun onCharacteristicReadRequest(device: BluetoothDevice, requestId: Int, offset: Int, c: BluetoothGattCharacteristic) {
            val v = advert
            when {
                c.uuid != ADVERT -> respond(device, requestId, BluetoothGatt.GATT_READ_NOT_PERMITTED)
                offset > v.size -> respond(device, requestId, BluetoothGatt.GATT_INVALID_OFFSET)
                else -> respond(device, requestId, BluetoothGatt.GATT_SUCCESS, offset, v.copyOfRange(offset, v.size))
            }
        }

        override fun onDescriptorReadRequest(device: BluetoothDevice, requestId: Int, offset: Int, d: BluetoothGattDescriptor) {
            respond(device, requestId, BluetoothGatt.GATT_SUCCESS, 0, BluetoothGattDescriptor.ENABLE_INDICATION_VALUE)
        }

        override fun onDescriptorWriteRequest(
            device: BluetoothDevice, requestId: Int, d: BluetoothGattDescriptor,
            preparedWrite: Boolean, responseNeeded: Boolean, offset: Int, value: ByteArray?,
        ) {
            if (responseNeeded) respond(device, requestId, BluetoothGatt.GATT_SUCCESS)
        }

        override fun onCharacteristicWriteRequest(
            device: BluetoothDevice, requestId: Int, c: BluetoothGattCharacteristic,
            preparedWrite: Boolean, responseNeeded: Boolean, offset: Int, value: ByteArray?,
        ) {
            if (c.uuid != WRITE || value == null) {
                if (responseNeeded) respond(device, requestId, BluetoothGatt.GATT_WRITE_NOT_PERMITTED)
                return
            }
            val p = peer(device)
            if (preparedWrite) {
                synchronized(p) {
                    if (offset == 0) p.parts.reset()
                    p.parts.write(value)
                }
                if (responseNeeded) respond(device, requestId, BluetoothGatt.GATT_SUCCESS, offset, value)
                return
            }
            if (responseNeeded) respond(device, requestId, BluetoothGatt.GATT_SUCCESS)
            arrived(p, value)
        }

        override fun onExecuteWrite(device: BluetoothDevice, requestId: Int, execute: Boolean) {
            val p = peer(device)
            val whole = synchronized(p) { p.parts.toByteArray().also { p.parts.reset() } }
            respond(device, requestId, BluetoothGatt.GATT_SUCCESS)
            if (execute && whole.isNotEmpty()) arrived(p, whole)
        }

        override fun onNotificationSent(device: BluetoothDevice, status: Int) {
            sent.offer(status)
        }
    }

    private fun arrived(p: Peer, packet: ByteArray) {
        // The first packet of a connection asks for one.
        if (packet.isEmpty() || packet[0].toInt() and 0x8F != 0x80) {
            p.inbox?.packet(packet)
            return
        }
        p.inbox?.end()
        val inbox = QuickShareInbox()
        p.inbox = inbox
        inbox.packet(packet)
        val link = QuickShareLink(context, p.device, 0, this)
        Thread({
            runCatching { share().acceptGatt(inbox, packetSize(p.mtu).toUInt(), link) }
                .onFailure { Log.w(TAG, "unusable GATT connection", it) }
        }, "quickshare-gatt").start()
    }

    /** Returns once the device has it. */
    fun indicate(device: BluetoothDevice, packet: ByteArray): Boolean = synchronized(sent) {
        val s = server ?: return false
        if (!peers.containsKey(device.address)) return false
        sent.clear()
        val asked = runCatching {
            if (Build.VERSION.SDK_INT >= 33) {
                s.notifyCharacteristicChanged(device, indicate, true, packet) == BluetoothStatusCodes.SUCCESS
            } else {
                @Suppress("DEPRECATION")
                indicate.value = packet
                @Suppress("DEPRECATION")
                s.notifyCharacteristicChanged(device, indicate, true)
            }
        }.getOrDefault(false)
        asked && sent.poll(5, TimeUnit.SECONDS) == BluetoothGatt.GATT_SUCCESS
    }

    /** Ends the connection with `device`. */
    fun drop(device: BluetoothDevice) {
        runCatching { server?.cancelConnection(device) }
    }
}
