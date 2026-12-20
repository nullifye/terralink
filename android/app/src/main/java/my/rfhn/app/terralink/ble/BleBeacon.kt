package my.rfhn.app.terralink.ble

import android.Manifest
import android.annotation.SuppressLint
import android.bluetooth.BluetoothAdapter
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothManager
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
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.os.Build
import android.os.ParcelUuid
import android.util.Base64
import android.util.Log
import androidx.core.content.ContextCompat

/**
 * BLE beacon for out-of-band IP/port exchange (shared format with macOS):
 * payload = [version=1][IPv4 ×4][port BE ×2][PeerID prefix ×4][L2CAP PSM BE ×2], and on PCs [flags].
 * The PSM (0 = none) lets peers open a Bluetooth link; with no IP the address is 0.0.0.0:0.
 * Flag 1: a PC that takes links through GATT instead (see PcLink), from 1.2.1.
 * Builds before 0.4.6 sent 11 bytes and ignore the PSM.
 * Android advertises it as Service Data on UUID 0x4460; macOS advertises the
 * Local Name "T" + base64url(payload). Both forms are parsed here.
 *
 * Bluetooth Long Range: phones with LE Coded PHY also send the same advert as an extended,
 * Coded-PHY advertising set (up to about 1 km in the open, phone to phone) and scan on every PHY;
 * a sighting on Coded PHY is reported so links to that peer are opened over Coded PHY too.
 */
class BleBeacon(
    private val context: Context,
    private val onAddress: (String, Int) -> Unit,
    /** (PeerID prefix as 8 hex chars, RSSI dBm), at most once per second per peer. */
    private val onRssi: (String, Int) -> Unit = { _, _ -> },
    /** A peer that accepts Bluetooth links: (PeerID prefix, device, its advert, both sides have an IP, seen on Coded PHY). */
    private val onLinkCandidate: (String, BluetoothDevice, Advert, Boolean, Boolean) -> Unit = { _, _, _, _, _ -> },
    /** Bluetooth was switched on (true) or off (false). */
    private val onBluetoothState: (Boolean) -> Unit = {},
) {
    companion object {
        private const val TAG = "TerraLinkBle"
        /** Made when first needed: unit tests, which read adverts, have no ParcelUuid. */
        val SERVICE: ParcelUuid by lazy { ParcelUuid.fromString("00004460-0000-1000-8000-00805F9B34FB") }
        private const val VERSION: Byte = 1
        private const val FLAG_PC_LINKS = 1

        fun idPrefix(peerId: String): ByteArray =
            ByteArray(4) { i -> peerId.substring(i * 2, i * 2 + 2).toIntOrNull(16)?.toByte() ?: 0 }

        /** Null when there is nothing to advertise (no IP and no Bluetooth link channel). */
        fun encode(ip: String?, port: Int, peerId: String, psm: Int): ByteArray? {
            val parts = ip?.split(".")?.mapNotNull { it.toIntOrNull() }?.takeIf { it.size == 4 }
            if (peerId.length < 8 || (parts == null && psm == 0)) return null
            val p = if (parts == null) 0 else port
            return byteArrayOf(VERSION) +
                (parts ?: listOf(0, 0, 0, 0)).map { it.toByte() }.toByteArray() +
                byteArrayOf((p shr 8).toByte(), p.toByte()) +
                idPrefix(peerId) +
                byteArrayOf((psm shr 8).toByte(), psm.toByte())
        }

        /** [pcLinks]: a PC that takes Bluetooth links. */
        class Advert(val ip: String?, val port: Int, val prefix: ByteArray, val psm: Int, val pcLinks: Boolean)

        fun decode(b: ByteArray): Advert? {
            if (b.size < 11 || b[0] != VERSION) return null
            val ip = (1..4).joinToString(".") { (b[it].toInt() and 0xff).toString() }
            val port = ((b[5].toInt() and 0xff) shl 8) or (b[6].toInt() and 0xff)
            val hasIp = port != 0 && b[1].toInt() != 0
            val psm = if (b.size >= 13) ((b[11].toInt() and 0xff) shl 8) or (b[12].toInt() and 0xff) else 0
            val pcLinks = b.size >= 14 && b[13].toInt() and FLAG_PC_LINKS != 0
            if (!hasIp && psm == 0 && !pcLinks) return null
            return Advert(if (hasIp) ip else null, if (hasIp) port else 0, b.copyOfRange(7, 11), psm, pcLinks)
        }

        fun fromLocalName(name: String?): ByteArray? {
            if (name == null || !name.startsWith("T") || name.length < 9) return null
            return runCatching {
                Base64.decode(name.substring(1), Base64.URL_SAFE or Base64.NO_PADDING or Base64.NO_WRAP)
            }.getOrNull()
        }
    }

    private val adapter = (context.getSystemService(Context.BLUETOOTH_SERVICE) as? BluetoothManager)?.adapter

    /** This phone can send and receive Bluetooth Long Range (LE Coded PHY) adverts. */
    val longRangeSupported: Boolean = runCatching {
        adapter?.isLeCodedPhySupported == true && adapter.isLeExtendedAdvertisingSupported
    }.getOrDefault(false)

    /** Long Range adverts and scanning (when supported); set from Settings. */
    @Volatile private var longRange = false
    /** The Coded-PHY advertising set's payload while it runs. */
    private var codedAdvertising: ByteArray? = null
    private var ownPrefix = ByteArray(4)
    private var advertising: ByteArray? = null
    private var scanning = false
    /** Listening L2CAP channel, advertised so peers can open Bluetooth links. */
    @Volatile private var psm = 0
    private var last: Triple<String?, Int, String>? = null

    private val stateReceiver = object : BroadcastReceiver() {
        override fun onReceive(c: Context, intent: Intent) {
            when (intent.getIntExtra(BluetoothAdapter.EXTRA_STATE, -1)) {
                BluetoothAdapter.STATE_ON -> {
                    onBluetoothState(true)
                    refresh()
                }
                BluetoothAdapter.STATE_TURNING_OFF, BluetoothAdapter.STATE_OFF -> {
                    // The stack drops scans and adverts with the radio; start both again when it is back.
                    scanning = false
                    advertising = null
                    codedAdvertising = null
                    onBluetoothState(false)
                }
            }
        }
    }

    init {
        Log.i(
            TAG,
            "Bluetooth Long Range: coded=${runCatching { adapter?.isLeCodedPhySupported }.getOrNull()} " +
                "extended=${runCatching { adapter?.isLeExtendedAdvertisingSupported }.getOrNull()} " +
                "maxAdv=${runCatching { adapter?.leMaximumAdvertisingDataLength }.getOrNull()}",
        )
        ContextCompat.registerReceiver(
            context, stateReceiver, IntentFilter(BluetoothAdapter.ACTION_STATE_CHANGED),
            ContextCompat.RECEIVER_NOT_EXPORTED,
        )
    }

    /** Sets the advertised Bluetooth link channel (0 = none) and re-advertises. */
    fun setPsm(value: Int) {
        if (psm == value) return
        psm = value
        refresh()
    }

    /** Turns Long Range adverts and scanning on or off (no effect when unsupported). */
    @Synchronized
    fun setLongRange(on: Boolean) {
        val want = on && longRangeSupported
        if (longRange == want) return
        longRange = want
        restartScan()
        refresh()
    }

    @SuppressLint("MissingPermission")
    private fun restartScan() {
        if (!scanning) return
        runCatching { adapter?.bluetoothLeScanner?.stopScan(scanCallback) }
        scanning = false
    }

    private fun refresh() {
        last?.let { (ip, port, id) -> update(ip, port, id) }
    }
    private val lastReported = HashMap<String, Long>()
    private val lastRssi = HashMap<String, Long>()

    private fun granted(p: String) =
        ContextCompat.checkSelfPermission(context, p) == PackageManager.PERMISSION_GRANTED

    private fun canScan() = if (Build.VERSION.SDK_INT >= 31) granted(Manifest.permission.BLUETOOTH_SCAN)
    else granted(Manifest.permission.ACCESS_FINE_LOCATION)

    private fun canAdvertise() = Build.VERSION.SDK_INT < 31 || granted(Manifest.permission.BLUETOOTH_ADVERTISE)

    private val advertiseCallback = object : AdvertiseCallback() {
        override fun onStartFailure(errorCode: Int) {
            Log.w(TAG, "advertise failed: $errorCode")
        }
    }

    private val codedCallback = object : AdvertisingSetCallback() {
        override fun onAdvertisingSetStarted(set: AdvertisingSet?, txPower: Int, status: Int) {
            if (status == ADVERTISE_SUCCESS) Log.i(TAG, "Long Range advert on (tx $txPower dBm)")
            else Log.w(TAG, "Long Range advert failed: $status")
        }
    }

    private val scanCallback = object : ScanCallback() {
        override fun onScanResult(callbackType: Int, result: ScanResult) {
            val record = result.scanRecord ?: return
            val payload = record.getServiceData(SERVICE) ?: fromLocalName(record.deviceName) ?: return
            val ad = decode(payload) ?: return
            if (ad.prefix.contentEquals(ownPrefix)) return
            val now = System.currentTimeMillis()
            val hex = ad.prefix.joinToString("") { "%02x".format(it.toInt() and 0xff) }
            if (now - (lastRssi[hex] ?: 0L) >= 1_000 && result.rssi in -127..20) {
                lastRssi[hex] = now
                onRssi(hex, result.rssi)
            }
            if (ad.psm != 0 || ad.pcLinks) {
                val coded = result.primaryPhy == BluetoothDevice.PHY_LE_CODED
                onLinkCandidate(hex, result.device, ad, ad.ip != null && last?.first != null, coded)
            }
            val ip = ad.ip ?: return
            val key = "$ip:${ad.port}"
            if (now - (lastReported[key] ?: 0L) < 30_000) return
            lastReported[key] = now
            onAddress(ip, ad.port)
        }
    }

    @SuppressLint("MissingPermission")
    @Synchronized
    fun update(ip: String?, port: Int, peerId: String) {
        last = Triple(ip, port, peerId)
        ownPrefix = idPrefix(peerId)
        val adapter = adapter ?: return
        if (!adapter.isEnabled) return
        try {
            if (!scanning && canScan()) {
                val settings = ScanSettings.Builder().setScanMode(ScanSettings.SCAN_MODE_LOW_POWER)
                // Extended adverts on every PHY the radio has, Coded (Long Range) included.
                if (longRange) settings.setLegacy(false).setPhy(ScanSettings.PHY_LE_ALL_SUPPORTED)
                adapter.bluetoothLeScanner?.startScan(
                    listOf(ScanFilter.Builder().setServiceUuid(SERVICE).build()),
                    settings.build(),
                    scanCallback,
                )
                scanning = true
            }
            val payload = encode(ip, port, peerId, psm)
            if (canAdvertise() && !payload.contentEquals(advertising)) {
                val adv = adapter.bluetoothLeAdvertiser ?: return
                adv.stopAdvertising(advertiseCallback)
                advertising = payload
                if (payload != null) {
                    adv.startAdvertising(
                        AdvertiseSettings.Builder()
                            .setAdvertiseMode(AdvertiseSettings.ADVERTISE_MODE_LOW_POWER)
                            .setTxPowerLevel(AdvertiseSettings.ADVERTISE_TX_POWER_MEDIUM)
                            // Peers connect to the advertised L2CAP channel.
                            .setConnectable(psm != 0)
                            .build(),
                        AdvertiseData.Builder()
                            .setIncludeDeviceName(false)
                            .addServiceUuid(SERVICE)
                            .addServiceData(SERVICE, payload)
                            .build(),
                        advertiseCallback,
                    )
                }
            }
            // A Long Range failure must not stop the normal advert.
            runCatching { updateCoded(if (longRange) payload else null) }
                .onFailure { Log.w(TAG, "Long Range advert unavailable", it) }
        } catch (e: SecurityException) {
            Log.w(TAG, "BLE permission missing", e)
        } catch (e: IllegalStateException) {
            Log.w(TAG, "BLE unavailable", e)
        }
    }

    /** Runs the Coded-PHY advertising set with `payload` (null stops it). */
    @SuppressLint("MissingPermission")
    private fun updateCoded(payload: ByteArray?) {
        if (payload.contentEquals(codedAdvertising) || !canAdvertise()) return
        val adv = adapter?.bluetoothLeAdvertiser ?: return
        if (codedAdvertising != null) adv.stopAdvertisingSet(codedCallback)
        codedAdvertising = payload
        if (payload == null) return
        adv.startAdvertisingSet(
            AdvertisingSetParameters.Builder()
                .setLegacyMode(false)
                .setConnectable(psm != 0)
                .setScannable(false)
                .setPrimaryPhy(BluetoothDevice.PHY_LE_CODED)
                .setSecondaryPhy(BluetoothDevice.PHY_LE_CODED)
                .setInterval(AdvertisingSetParameters.INTERVAL_HIGH)
                .setTxPowerLevel(AdvertisingSetParameters.TX_POWER_HIGH)
                .build(),
            AdvertiseData.Builder()
                .setIncludeDeviceName(false)
                .addServiceData(SERVICE, payload)
                .build(),
            null, null, null, codedCallback,
        )
    }

    @SuppressLint("MissingPermission")
    @Synchronized
    fun stop() {
        runCatching { context.unregisterReceiver(stateReceiver) }
        try {
            if (scanning) adapter?.bluetoothLeScanner?.stopScan(scanCallback)
            adapter?.bluetoothLeAdvertiser?.stopAdvertising(advertiseCallback)
            if (codedAdvertising != null) adapter?.bluetoothLeAdvertiser?.stopAdvertisingSet(codedCallback)
        } catch (_: Exception) {
        }
        scanning = false
        advertising = null
        codedAdvertising = null
    }
}
