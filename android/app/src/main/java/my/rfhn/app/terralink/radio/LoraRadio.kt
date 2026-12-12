package my.rfhn.app.terralink.radio

import android.annotation.SuppressLint
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothGatt
import android.bluetooth.BluetoothGattCallback
import android.bluetooth.BluetoothGattCharacteristic
import android.bluetooth.BluetoothGattDescriptor
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothProfile
import android.bluetooth.le.ScanCallback
import android.bluetooth.le.ScanFilter
import android.bluetooth.le.ScanResult
import android.bluetooth.le.ScanSettings
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.ParcelUuid
import android.util.Log
import androidx.core.content.ContextCompat
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import uniffi.terralink_core.RadioDelegate
import java.util.UUID
import java.util.concurrent.atomic.AtomicInteger

/**
 * A LoRa radio running the open Meshtastic firmware, connected over Bluetooth (GATT). This class
 * only moves the radio's client-API messages: ToRadio writes from the core, and FromRadio values
 * read until empty after every write and every FromNum notification. The core speaks the API and
 * carries TerraLink frames as private-app packets on the radio's LoRa mesh.
 *
 * All GATT work runs on one thread, one operation at a time (Android allows one outstanding GATT
 * operation per connection). The chosen radio is remembered and reconnected automatically.
 */
@SuppressLint("MissingPermission")
class LoraRadio(private val context: Context) : RadioDelegate {
    companion object {
        private const val TAG = "TerraLinkLora"
        val SERVICE: UUID = UUID.fromString("6ba1b218-15a8-461f-9fa8-5dcae273eafd")
        private val TO_RADIO: UUID = UUID.fromString("f75c76d2-129e-4dad-a1dd-7866124401e7")
        private val FROM_RADIO: UUID = UUID.fromString("2c55e69e-4993-11ed-b878-0242ac120002")
        private val FROM_NUM: UUID = UUID.fromString("ed9da18c-a800-4f66-a670-aa7547e34453")
        private val CCCD: UUID = UUID.fromString("00002902-0000-1000-8000-00805f9b34fb")
        private const val MTU = 512
        /** ToRadio writes queued before more are refused (the core's outbox retries). */
        private const val WRITE_QUEUE = 64
        private const val OP_TIMEOUT_MS = 10_000L
        private const val RECONNECT_MS = 5_000L
        private const val SCAN_MS = 12_000L
        private const val PREF_ADDRESS = "lora_address"
        private const val PREF_NAME = "lora_name"

        /** Radio ids stay unique for the life of the process. */
        private val nextId = AtomicInteger(1)
    }

    enum class Phase { NONE, PAIRING, CONNECTING, CONNECTED, WAITING }

    data class State(val phase: Phase, val name: String = "", val address: String = "", val detail: String = "")

    data class Found(val address: String, val name: String, val rssi: Int)

    private val _state = MutableStateFlow(State(Phase.NONE))
    val state: StateFlow<State> = _state.asStateFlow()
    private val _found = MutableStateFlow<List<Found>>(emptyList())
    val found: StateFlow<List<Found>> = _found.asStateFlow()
    private val _scanning = MutableStateFlow(false)
    val scanning: StateFlow<Boolean> = _scanning.asStateFlow()

    private val prefs = context.getSharedPreferences("terralink", Context.MODE_PRIVATE)
    private val adapter = (context.getSystemService(Context.BLUETOOTH_SERVICE) as? BluetoothManager)?.adapter
    private val thread = HandlerThread("tl-lora").apply { start() }
    private val handler = Handler(thread.looper)

    private sealed class Op {
        class Write(val data: ByteArray) : Op()
        object Read : Op()
        object Notify : Op()
    }

    // Everything below is touched on `handler`'s thread only (except `pending`).
    private var gatt: BluetoothGatt? = null
    private var toRadio: BluetoothGattCharacteristic? = null
    private var fromRadio: BluetoothGattCharacteristic? = null
    private var fromNum: BluetoothGattCharacteristic? = null
    private var radioId: UInt? = null
    private val ops = ArrayDeque<Op>()
    private var busy: Op? = null
    private var draining = false
    /** The radio we want connected (null: none). */
    private var wanted: String? = null
    private var wantedName = ""
    private val pending = AtomicInteger(0)
    private var bonding = false

    private val opTimeout = Runnable {
        Log.w(TAG, "radio stopped answering; reconnecting")
        gatt?.disconnect()
        lost()
    }

    private val bondReceiver = object : BroadcastReceiver() {
        override fun onReceive(c: Context, intent: Intent) {
            val device: BluetoothDevice? = if (Build.VERSION.SDK_INT >= 33) {
                intent.getParcelableExtra(BluetoothDevice.EXTRA_DEVICE, BluetoothDevice::class.java)
            } else {
                @Suppress("DEPRECATION") intent.getParcelableExtra(BluetoothDevice.EXTRA_DEVICE)
            }
            val bond = intent.getIntExtra(BluetoothDevice.EXTRA_BOND_STATE, BluetoothDevice.ERROR)
            handler.post {
                if (!bonding || device?.address != wanted) return@post
                when (bond) {
                    BluetoothDevice.BOND_BONDED -> {
                        bonding = false
                        open()
                    }
                    BluetoothDevice.BOND_NONE -> {
                        bonding = false
                        set(Phase.NONE, "Pairing failed or was cancelled. Check the PIN on the radio's screen (or 123456).")
                    }
                }
            }
        }
    }

    init {
        ContextCompat.registerReceiver(
            context, bondReceiver, IntentFilter(BluetoothDevice.ACTION_BOND_STATE_CHANGED),
            ContextCompat.RECEIVER_NOT_EXPORTED,
        )
    }

    /** Reconnects the remembered radio, if any (the service started). */
    fun start() {
        val address = prefs.getString(PREF_ADDRESS, null) ?: return
        val name = prefs.getString(PREF_NAME, "") ?: ""
        handler.post {
            wanted = address
            wantedName = name
            open()
        }
    }

    /** Connects to the radio at `address` and remembers it. */
    fun connect(address: String, name: String) {
        stopScan()
        prefs.edit().putString(PREF_ADDRESS, address).putString(PREF_NAME, name).apply()
        handler.post {
            if (wanted == address && gatt != null) return@post
            close()
            wanted = address
            wantedName = name
            open()
        }
    }

    /** Disconnects and forgets the radio. */
    fun forget() {
        prefs.edit().remove(PREF_ADDRESS).remove(PREF_NAME).apply()
        handler.post {
            wanted = null
            close()
            set(Phase.NONE)
        }
    }

    /** The service stops: disconnect, but keep the radio remembered. */
    fun shutdown() {
        stopScan()
        runCatching { context.unregisterReceiver(bondReceiver) }
        handler.post {
            wanted = null
            close()
            thread.quitSafely()
        }
    }

    // ------------------------------------------------------------ scanning

    private val scanCallback = object : ScanCallback() {
        override fun onScanResult(callbackType: Int, result: ScanResult) {
            val name = result.scanRecord?.deviceName ?: runCatching { result.device.name }.getOrNull() ?: "Meshtastic radio"
            val f = Found(result.device.address, name, result.rssi)
            _found.value = (_found.value.filter { it.address != f.address } + f).sortedByDescending { it.rssi }
        }
    }

    private val scanStop = Runnable { stopScan() }

    /** Looks for Meshtastic radios nearby for a few seconds. */
    fun scan() {
        val scanner = adapter?.takeIf { it.isEnabled }?.bluetoothLeScanner ?: return
        if (_scanning.value) return
        _found.value = emptyList()
        try {
            scanner.startScan(
                listOf(ScanFilter.Builder().setServiceUuid(ParcelUuid(SERVICE)).build()),
                ScanSettings.Builder().setScanMode(ScanSettings.SCAN_MODE_LOW_LATENCY).build(),
                scanCallback,
            )
            _scanning.value = true
            handler.postDelayed(scanStop, SCAN_MS)
        } catch (e: SecurityException) {
            Log.w(TAG, "BLUETOOTH_SCAN missing", e)
        }
    }

    fun stopScan() {
        handler.removeCallbacks(scanStop)
        if (!_scanning.value) return
        _scanning.value = false
        runCatching { adapter?.bluetoothLeScanner?.stopScan(scanCallback) }
    }

    // ------------------------------------------------------------ connection

    private fun set(phase: Phase, detail: String = "") {
        _state.value = State(phase, wantedName, wanted ?: "", detail)
    }

    private fun open(autoConnect: Boolean = false) {
        val address = wanted ?: return
        val adapter = adapter?.takeIf { it.isEnabled } ?: return set(Phase.WAITING, "Bluetooth is off")
        val device = runCatching { adapter.getRemoteDevice(address) }.getOrNull() ?: return set(Phase.NONE, "Unknown radio")
        try {
            if (device.bondState == BluetoothDevice.BOND_NONE) {
                // Meshtastic radios only talk to paired phones. The system asks for the PIN.
                bonding = true
                set(Phase.PAIRING, "Enter the PIN shown on the radio (radios without a screen use 123456)")
                if (!device.createBond()) {
                    bonding = false
                    set(Phase.NONE, "Pairing could not start")
                }
                return
            }
            set(if (autoConnect) Phase.WAITING else Phase.CONNECTING, if (autoConnect) "Out of range: reconnecting when it is back" else "")
            gatt = device.connectGatt(context, autoConnect, callback, BluetoothDevice.TRANSPORT_LE)
        } catch (e: SecurityException) {
            set(Phase.NONE, "Bluetooth permission missing")
        }
    }

    /** Drops the connection's state and tells the core the radio is gone. */
    private fun close() {
        handler.removeCallbacks(opTimeout)
        radioId?.let { uniffi.terralink_core.radioDetached(it) }
        radioId = null
        ops.clear()
        busy = null
        draining = false
        pending.set(0)
        toRadio = null
        fromRadio = null
        fromNum = null
        gatt?.let {
            runCatching { it.disconnect() }
            runCatching { it.close() }
        }
        gatt = null
    }

    /** The connection dropped: reconnect while the radio is wanted. */
    private fun lost() {
        close()
        if (wanted == null) return set(Phase.NONE)
        set(Phase.WAITING, "Out of range: reconnecting when it is back")
        handler.postDelayed({ if (gatt == null && wanted != null) open(autoConnect = true) }, RECONNECT_MS)
    }

    private val callback = object : BluetoothGattCallback() {
        override fun onConnectionStateChange(g: BluetoothGatt, status: Int, newState: Int) {
            handler.post {
                if (g !== gatt) return@post
                when (newState) {
                    BluetoothProfile.STATE_CONNECTED -> {
                        set(Phase.CONNECTING, "Setting up")
                        if (!g.requestMtu(MTU)) g.discoverServices()
                    }
                    BluetoothProfile.STATE_DISCONNECTED -> lost()
                }
            }
        }

        override fun onMtuChanged(g: BluetoothGatt, mtu: Int, status: Int) {
            handler.post { if (g === gatt) g.discoverServices() }
        }

        override fun onServicesDiscovered(g: BluetoothGatt, status: Int) {
            handler.post {
                if (g !== gatt) return@post
                val svc = g.getService(SERVICE)
                toRadio = svc?.getCharacteristic(TO_RADIO)
                fromRadio = svc?.getCharacteristic(FROM_RADIO)
                fromNum = svc?.getCharacteristic(FROM_NUM)
                if (toRadio == null || fromRadio == null || fromNum == null) {
                    wanted = null
                    close()
                    set(Phase.NONE, "This device isn't a Meshtastic radio")
                    return@post
                }
                enqueue(Op.Notify)
            }
        }

        override fun onDescriptorWrite(g: BluetoothGatt, d: BluetoothGattDescriptor, status: Int) {
            handler.post {
                if (g !== gatt) return@post
                done()
                if (radioId == null) {
                    // Ready for the core: it starts the configuration download.
                    val id = nextId.getAndIncrement().toUInt()
                    radioId = id
                    set(Phase.CONNECTED)
                    Log.i(TAG, "radio $wantedName connected as $id")
                    uniffi.terralink_core.radioAttached(id, wantedName)
                }
                next()
            }
        }

        override fun onCharacteristicWrite(g: BluetoothGatt, c: BluetoothGattCharacteristic, status: Int) {
            handler.post {
                if (g !== gatt) return@post
                release()
                done()
                // The radio answers in FromRadio.
                drain()
                next()
            }
        }

        override fun onCharacteristicRead(g: BluetoothGatt, c: BluetoothGattCharacteristic, value: ByteArray, status: Int) {
            handler.post { onRead(g, value, status) }
        }

        @Deprecated("Before Android 13")
        override fun onCharacteristicRead(g: BluetoothGatt, c: BluetoothGattCharacteristic, status: Int) {
            @Suppress("DEPRECATION") val value = c.value ?: ByteArray(0)
            handler.post { onRead(g, value, status) }
        }

        override fun onCharacteristicChanged(g: BluetoothGatt, c: BluetoothGattCharacteristic, value: ByteArray) {
            handler.post { if (g === gatt) drain() }
        }

        @Deprecated("Before Android 13")
        override fun onCharacteristicChanged(g: BluetoothGatt, c: BluetoothGattCharacteristic) {
            handler.post { if (g === gatt) drain() }
        }
    }

    private fun onRead(g: BluetoothGatt, value: ByteArray, status: Int) {
        if (g !== gatt) return
        done()
        val id = radioId
        if (status != BluetoothGatt.GATT_SUCCESS || value.isEmpty() || id == null) {
            draining = false
        } else {
            uniffi.terralink_core.radioData(id, value)
            // Keep reading until the radio has nothing more.
            ops.addFirst(Op.Read)
        }
        next()
    }

    // ------------------------------------------------------------ operation queue

    private fun drain() {
        if (draining) return
        draining = true
        enqueue(Op.Read)
    }

    private fun enqueue(op: Op) {
        ops.addLast(op)
        next()
    }

    private fun done() {
        busy = null
        handler.removeCallbacks(opTimeout)
    }

    private fun next() {
        if (busy != null) return
        val g = gatt ?: return
        val op = ops.removeFirstOrNull() ?: return
        val started = try {
            when (op) {
                is Op.Write -> write(g, op.data)
                Op.Read -> fromRadio?.let { g.readCharacteristic(it) } ?: false
                Op.Notify -> enableNotify(g)
            }
        } catch (e: SecurityException) {
            false
        }
        if (!started) {
            if (op is Op.Write) release()
            if (op == Op.Read) draining = false
            handler.post { next() }
            return
        }
        busy = op
        handler.postDelayed(opTimeout, OP_TIMEOUT_MS)
    }

    private fun write(g: BluetoothGatt, data: ByteArray): Boolean {
        val c = toRadio ?: return false
        return if (Build.VERSION.SDK_INT >= 33) {
            g.writeCharacteristic(c, data, BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT) == BluetoothGatt.GATT_SUCCESS
        } else {
            @Suppress("DEPRECATION")
            c.value = data
            c.writeType = BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT
            @Suppress("DEPRECATION")
            g.writeCharacteristic(c)
        }
    }

    private fun enableNotify(g: BluetoothGatt): Boolean {
        val c = fromNum ?: return false
        if (!g.setCharacteristicNotification(c, true)) return false
        val d = c.getDescriptor(CCCD) ?: return false
        val on = BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE
        return if (Build.VERSION.SDK_INT >= 33) {
            g.writeDescriptor(d, on) == BluetoothGatt.GATT_SUCCESS
        } else {
            @Suppress("DEPRECATION")
            d.value = on
            @Suppress("DEPRECATION")
            g.writeDescriptor(d)
        }
    }

    private fun release() {
        pending.updateAndGet { maxOf(0, it - 1) }
    }

    // ------------------------------------------------------------ RadioDelegate (core thread)

    override fun writeToRadio(radioId: UInt, data: ByteArray): Boolean {
        if (pending.incrementAndGet() > WRITE_QUEUE) {
            pending.decrementAndGet()
            return false
        }
        handler.post {
            if (this.radioId != radioId) {
                release()
                return@post
            }
            enqueue(Op.Write(data))
        }
        return true
    }
}
