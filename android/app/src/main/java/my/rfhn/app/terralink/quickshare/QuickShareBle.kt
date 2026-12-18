package my.rfhn.app.terralink.quickshare

import android.Manifest
import android.annotation.SuppressLint
import android.bluetooth.BluetoothAdapter
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothServerSocket
import android.bluetooth.BluetoothSocket
import android.bluetooth.le.AdvertiseCallback
import android.bluetooth.le.AdvertiseData
import android.bluetooth.le.AdvertiseSettings
import android.bluetooth.le.AdvertisingSet
import android.bluetooth.le.AdvertisingSetCallback
import android.bluetooth.le.AdvertisingSetParameters
import android.bluetooth.le.ScanCallback
import android.bluetooth.le.ScanFilter
import android.bluetooth.le.ScanResult
import android.bluetooth.le.ScanSettings
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.os.ParcelUuid
import android.os.SystemClock
import android.system.Os
import android.system.OsConstants
import android.util.Log
import androidx.annotation.RequiresApi
import androidx.core.content.ContextCompat
import uniffi.terralink_core.QuickShare
import uniffi.terralink_core.QuickShareBleDevice
import uniffi.terralink_core.QuickShareDevice
import java.io.FileInputStream
import java.io.FileOutputStream
import java.io.IOException
import java.util.concurrent.Executors

/**
 * Quick Share without a shared Wi-Fi: finds devices by Bluetooth, lets others find this phone, and
 * opens the channel over which they agree. PCs open none: with them it's GATT (QuickShareGatt).
 * Apart from the chats' Bluetooth (BleLinks, BleBeacon) on purpose. Needs Android 10; on older phones it does nothing. Everything here runs on the main
 * thread unless noted.
 */
@SuppressLint("MissingPermission", "NewApi") // checked in `adapter`
class QuickShareBle(
    private val context: Context,
    private val share: () -> QuickShare,
    /** No questions to other devices during a transfer. */
    private val busy: () -> Boolean,
    private val onChange: () -> Unit,
) {
    class Found(val device: QuickShareDevice, val bluetooth: BluetoothDevice, val psm: Int, val since: Long)

    companion object {
        private const val TAG = "QuickShare"
        private const val FORGET_MS = 20_000L
        private const val TIDY_MS = 5_000L
        private const val ASK_AGAIN_MS = 6_000L
        private const val MAX_ASKS = 4
        /** Weaker than this, a connection rarely works. */
        private const val WEAKEST = -88
        private val SERVICE: ParcelUuid = ParcelUuid.fromString("0000fef3-0000-1000-8000-00805f9b34fb")

        val supported = Build.VERSION.SDK_INT >= 29

        /** What to ask for, so that it also works without a shared Wi-Fi. */
        fun missingPermissions(ctx: Context): List<String> = when {
            !supported -> emptyList()
            Build.VERSION.SDK_INT >= 31 -> listOfNotNull(
                Manifest.permission.BLUETOOTH_SCAN, Manifest.permission.BLUETOOTH_ADVERTISE, Manifest.permission.BLUETOOTH_CONNECT,
                if (Build.VERSION.SDK_INT >= 33) Manifest.permission.NEARBY_WIFI_DEVICES else Manifest.permission.ACCESS_FINE_LOCATION,
            )
            else -> listOf(Manifest.permission.ACCESS_FINE_LOCATION)
        }.filter { ContextCompat.checkSelfPermission(ctx, it) != PackageManager.PERMISSION_GRANTED }
    }

    private val main = Handler(Looper.getMainLooper())

    /** Null when Bluetooth can't be used now. */
    private val adapter: BluetoothAdapter?
        get() = (context.getSystemService(Context.BLUETOOTH_SERVICE) as? BluetoothManager)?.adapter
            ?.takeIf { it.isEnabled && missingPermissions(context).isEmpty() && supported }

    val usable get() = adapter != null

    // ---- This phone, while it receives ----

    private var server: BluetoothServerSocket? = null
    private var host: GattHost? = null
    private var announcement: AdvertiseCallback? = null
    private var extended: AdvertisingSetCallback? = null

    fun listen() {
        stopListening()
        val adapter = adapter ?: return
        runCatching {
            // A channel for phones. PCs can't open one: they connect to this phone's service.
            val s = runCatching { adapter.listenUsingInsecureL2capChannel() }
                .onFailure { Log.w(TAG, "no Bluetooth channel", it) }.getOrNull()
            server = s
            val advert = share().bluetoothAdvert((s?.psm ?: 0).toUShort())
            host = GattHost(context, share).takeIf { it.open(advert.full) }
            if (host == null) Log.w(TAG, "no Quick Share service for PCs")
            announce(adapter, advert.header, advert.full)
            s?.let { Thread({ accept(it) }, "quickshare-bluetooth").start() }
        }.onFailure {
            Log.w(TAG, "receiving by Bluetooth failed", it)
            stopListening()
        }
    }

    /** On its own thread, until the channel is closed. */
    private fun accept(s: BluetoothServerSocket) {
        while (true) {
            val socket = try {
                s.accept()
            } catch (_: IOException) {
                return
            }
            runCatching { share().acceptBluetooth(carry(socket), QuickShareLink(context, null, 0)) }
                .onFailure {
                    Log.w(TAG, "unusable Bluetooth connection", it)
                    runCatching { socket.close() }
                }
        }
    }

    /** Nobody new can connect. A transfer that is running goes on. */
    fun stopListening() {
        runCatching { server?.close() }
        server = null
        host?.retire()
        host = null
        val advertiser = adapter?.bluetoothLeAdvertiser
        runCatching { announcement?.let { advertiser?.stopAdvertising(it) } }
        runCatching { extended?.let { advertiser?.stopAdvertisingSet(it) } }
        announcement = null
        extended = null
    }

    private fun announce(adapter: BluetoothAdapter, header: ByteArray, full: ByteArray) {
        val advertiser = adapter.bluetoothLeAdvertiser ?: return
        fun data(b: ByteArray) = AdvertiseData.Builder().setIncludeDeviceName(false).addServiceData(SERVICE, b).build()
        val callback = object : AdvertiseCallback() {
            override fun onStartFailure(error: Int) {
                Log.w(TAG, "announcing by Bluetooth failed: $error")
            }
        }
        advertiser.startAdvertising(
            AdvertiseSettings.Builder()
                .setAdvertiseMode(AdvertiseSettings.ADVERTISE_MODE_LOW_LATENCY)
                .setTxPowerLevel(AdvertiseSettings.ADVERTISE_TX_POWER_HIGH)
                .setConnectable(true)
                .build(),
            data(header),
            callback,
        )
        announcement = callback

        // Newer phones read everything at once from the extended kind, without asking.
        if (!adapter.isLeExtendedAdvertisingSupported || adapter.leMaximumAdvertisingDataLength < full.size + 8) return
        val set = object : AdvertisingSetCallback() {
            override fun onAdvertisingSetStarted(set: AdvertisingSet?, power: Int, status: Int) {
                if (status != ADVERTISE_SUCCESS) Log.w(TAG, "extended announcing failed: $status")
            }
        }
        runCatching {
            advertiser.startAdvertisingSet(
                AdvertisingSetParameters.Builder()
                    .setLegacyMode(false)
                    .setConnectable(true)
                    .setScannable(false)
                    .setPrimaryPhy(BluetoothDevice.PHY_LE_1M)
                    .setSecondaryPhy(BluetoothDevice.PHY_LE_1M)
                    .setInterval(AdvertisingSetParameters.INTERVAL_LOW)
                    .setTxPowerLevel(AdvertisingSetParameters.TX_POWER_HIGH)
                    .build(),
                data(full), null, null, null, set,
            )
            extended = set
        }.onFailure { Log.w(TAG, "extended announcing failed", it) }
    }

    // ---- Other devices ----

    private var scan: ScanCallback? = null
    private val seen = HashMap<String, Found>()
    private val lastSeen = HashMap<String, Long>()
    /** Answers of devices that had to be asked, by the version of their announcement. */
    private val answers = HashMap<UInt, String?>()
    private val asks = HashMap<UInt, Int>()
    private val asking = HashSet<UInt>()
    private val asker = Executors.newSingleThreadExecutor { Thread(it, "quickshare-ask") }

    val found: Collection<Found> get() = seen.values

    fun search() {
        if (scan != null) return
        val adapter = adapter ?: return
        val scanner = adapter.bluetoothLeScanner ?: return
        val callback = object : ScanCallback() {
            override fun onScanResult(type: Int, result: ScanResult) {
                main.post { if (scan === this) sighted(result) }
            }
            override fun onScanFailed(error: Int) {
                Log.w(TAG, "searching by Bluetooth failed: $error")
                main.post { if (scan === this) scan = null }
            }
        }
        runCatching {
            scanner.startScan(
                listOf(ScanFilter.Builder().setServiceData(SERVICE, byteArrayOf(), byteArrayOf()).build()),
                ScanSettings.Builder()
                    .setScanMode(ScanSettings.SCAN_MODE_LOW_LATENCY)
                    .setLegacy(!adapter.isLeExtendedAdvertisingSupported)
                    .build(),
                callback,
            )
            scan = callback
            main.postDelayed(tidy, TIDY_MS)
        }.onFailure { Log.w(TAG, "searching by Bluetooth failed", it) }
    }

    fun stopSearch() {
        main.removeCallbacks(tidy)
        scan?.let { s -> runCatching { adapter?.bluetoothLeScanner?.stopScan(s) } }
        scan = null
        forget()
    }

    /** With a new code, devices may answer differently. */
    fun forget() {
        seen.clear()
        lastSeen.clear()
        answers.clear()
        asks.clear()
    }

    private val tidy = object : Runnable {
        override fun run() {
            val now = SystemClock.elapsedRealtime()
            val gone = lastSeen.filterValues { now - it > FORGET_MS }.keys.toList()
            gone.forEach {
                seen.remove(it)
                lastSeen.remove(it)
            }
            if (gone.isNotEmpty()) onChange()
            main.postDelayed(this, TIDY_MS)
        }
    }

    private fun sighted(r: ScanResult) {
        val data = r.scanRecord?.getServiceData(SERVICE) ?: return
        // Phones open a channel; PCs only take GATT connections.
        val read = share().let { it.nearbyBluetooth(data) ?: it.nearbyGatt(data) } ?: return
        val psm = read.psm.toInt()
        read.device?.let { return add(it, r.device, psm) }
        val version = read.version
        if (version in answers) {
            val known = answers[version]?.let { seen[it] } ?: return
            // Its Bluetooth address changes now and then.
            return add(known.device, r.device, psm)
        }
        if (r.rssi < WEAKEST || version in asking || busy() || asks.getOrDefault(version, 0) >= MAX_ASKS) return
        asking += version
        asks[version] = asks.getOrDefault(version, 0) + 1
        val current = scan
        asker.execute {
            val answer = runCatching {
                if (psm == 0) return@runCatching askGatt(r.device)
                val socket = r.device.createInsecureL2capChannel(psm)
                try {
                    socket.connect()
                } catch (e: IOException) {
                    runCatching { socket.close() }
                    throw e
                }
                share().askBluetooth(carry(socket), psm.toUShort())
            }.onFailure { Log.i(TAG, "a device didn't say who it is: ${it.message}") }
            main.post {
                if (scan !== current || scan == null) {
                    asking -= version
                    return@post
                }
                if (answer.isFailure) {
                    main.postDelayed({ asking -= version }, ASK_AGAIN_MS)
                } else {
                    asking -= version
                    val device = answer.getOrNull()?.device
                    // No device: it is hidden, or went away while it was asked.
                    if (device != null || asks.getOrDefault(version, 0) >= 2) answers[version] = device?.id
                    device?.let { add(it, r.device, psm) }
                }
            }
        }
    }

    /** On the asking thread. */
    private fun askGatt(d: BluetoothDevice): QuickShareBleDevice? {
        val c = GattClient(context, d)
        try {
            if (!c.open()) throw IOException("no Quick Share service")
            val full = c.readAdvert() ?: throw IOException("its announcement can't be read")
            return share().nearbyGatt(full)
        } finally {
            c.close()
        }
    }

    private fun add(device: QuickShareDevice, bluetooth: BluetoothDevice, psm: Int) {
        val now = SystemClock.elapsedRealtime()
        lastSeen[device.id] = now
        val before = seen[device.id]
        seen[device.id] = Found(device, bluetooth, psm, before?.since ?: now)
        if (before?.device != device) onChange()
    }
}

/**
 * Passes a Bluetooth channel to the library through a pair of local sockets, on two threads, and
 * returns the library's end. Either side closing closes both. Safe on any thread.
 */
internal fun carry(socket: BluetoothSocket): Int {
    val (ours, theirs) = ParcelFileDescriptor.createSocketPair()
    var running = 2
    val lock = Any()
    fun done() {
        runCatching { Os.shutdown(ours.fileDescriptor, OsConstants.SHUT_RDWR) }
        runCatching { socket.close() }
        val last = synchronized(lock) { --running == 0 }
        if (last) runCatching { ours.close() }
    }
    Thread({
        runCatching {
            val out = FileOutputStream(ours.fileDescriptor)
            val from = socket.inputStream
            val buffer = ByteArray(16 * 1024)
            while (true) {
                val n = from.read(buffer)
                if (n < 0) break
                out.write(buffer, 0, n)
            }
        }
        done()
    }, "quickshare-ble-in").start()
    Thread({
        runCatching {
            val from = FileInputStream(ours.fileDescriptor)
            val out = socket.outputStream
            val buffer = ByteArray(16 * 1024)
            while (true) {
                val n = from.read(buffer)
                if (n < 0) break
                out.write(buffer, 0, n)
            }
            // The last words are still in the air.
            Thread.sleep(400)
        }
        done()
    }, "quickshare-ble-out").start()
    return theirs.detachFd()
}
