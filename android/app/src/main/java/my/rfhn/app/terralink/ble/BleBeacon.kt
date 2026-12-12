package my.rfhn.app.terralink.ble

import android.Manifest
import android.annotation.SuppressLint
import android.bluetooth.BluetoothManager
import android.bluetooth.le.AdvertiseCallback
import android.bluetooth.le.AdvertiseData
import android.bluetooth.le.AdvertiseSettings
import android.bluetooth.le.ScanCallback
import android.bluetooth.le.ScanFilter
import android.bluetooth.le.ScanResult
import android.bluetooth.le.ScanSettings
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.os.ParcelUuid
import android.util.Base64
import android.util.Log
import androidx.core.content.ContextCompat

/**
 * BLE beacon for out-of-band IP/port exchange (shared format with macOS):
 * payload = [version=1][IPv4 ×4][port BE ×2][PeerID prefix ×4].
 * Android advertises it as Service Data on UUID 0x4460; macOS advertises the
 * Local Name "T" + base64url(payload). Both forms are parsed here.
 */
class BleBeacon(
    private val context: Context,
    private val onAddress: (String, Int) -> Unit,
    /** (PeerID prefix as 8 hex chars, RSSI dBm), at most once per second per peer. */
    private val onRssi: (String, Int) -> Unit = { _, _ -> },
) {
    companion object {
        private const val TAG = "TerraLinkBle"
        val SERVICE: ParcelUuid = ParcelUuid.fromString("00004460-0000-1000-8000-00805F9B34FB")
        private const val VERSION: Byte = 1

        fun idPrefix(peerId: String): ByteArray =
            ByteArray(4) { i -> peerId.substring(i * 2, i * 2 + 2).toIntOrNull(16)?.toByte() ?: 0 }

        fun encode(ip: String, port: Int, peerId: String): ByteArray? {
            val parts = ip.split(".").mapNotNull { it.toIntOrNull() }
            if (parts.size != 4 || peerId.length < 8) return null
            return byteArrayOf(VERSION) +
                parts.map { it.toByte() }.toByteArray() +
                byteArrayOf((port shr 8).toByte(), port.toByte()) +
                idPrefix(peerId)
        }

        fun decode(b: ByteArray): Triple<String, Int, ByteArray>? {
            if (b.size < 11 || b[0] != VERSION) return null
            val ip = (1..4).joinToString(".") { (b[it].toInt() and 0xff).toString() }
            val port = ((b[5].toInt() and 0xff) shl 8) or (b[6].toInt() and 0xff)
            if (port == 0 || b[1].toInt() == 0) return null
            return Triple(ip, port, b.copyOfRange(7, 11))
        }

        fun fromLocalName(name: String?): ByteArray? {
            if (name == null || !name.startsWith("T") || name.length < 9) return null
            return runCatching {
                Base64.decode(name.substring(1), Base64.URL_SAFE or Base64.NO_PADDING or Base64.NO_WRAP)
            }.getOrNull()
        }
    }

    private val adapter = (context.getSystemService(Context.BLUETOOTH_SERVICE) as? BluetoothManager)?.adapter
    private var ownPrefix = ByteArray(4)
    private var advertising: ByteArray? = null
    private var scanning = false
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

    private val scanCallback = object : ScanCallback() {
        override fun onScanResult(callbackType: Int, result: ScanResult) {
            val record = result.scanRecord ?: return
            val payload = record.getServiceData(SERVICE) ?: fromLocalName(record.deviceName) ?: return
            val (ip, port, prefix) = decode(payload) ?: return
            if (prefix.contentEquals(ownPrefix)) return
            val now = System.currentTimeMillis()
            val hex = prefix.joinToString("") { "%02x".format(it.toInt() and 0xff) }
            if (now - (lastRssi[hex] ?: 0L) >= 1_000 && result.rssi in -127..20) {
                lastRssi[hex] = now
                onRssi(hex, result.rssi)
            }
            val key = "$ip:$port"
            if (now - (lastReported[key] ?: 0L) < 30_000) return
            lastReported[key] = now
            onAddress(ip, port)
        }
    }

    @SuppressLint("MissingPermission")
    fun update(ip: String?, port: Int, peerId: String) {
        ownPrefix = idPrefix(peerId)
        val adapter = adapter ?: return
        if (!adapter.isEnabled) return
        try {
            if (!scanning && canScan()) {
                adapter.bluetoothLeScanner?.startScan(
                    listOf(ScanFilter.Builder().setServiceUuid(SERVICE).build()),
                    ScanSettings.Builder().setScanMode(ScanSettings.SCAN_MODE_LOW_POWER).build(),
                    scanCallback,
                )
                scanning = true
            }
            val payload = ip?.let { encode(it, port, peerId) }
            if (canAdvertise() && !payload.contentEquals(advertising)) {
                val adv = adapter.bluetoothLeAdvertiser ?: return
                adv.stopAdvertising(advertiseCallback)
                advertising = payload
                if (payload != null) {
                    adv.startAdvertising(
                        AdvertiseSettings.Builder()
                            .setAdvertiseMode(AdvertiseSettings.ADVERTISE_MODE_LOW_POWER)
                            .setTxPowerLevel(AdvertiseSettings.ADVERTISE_TX_POWER_MEDIUM)
                            .setConnectable(false)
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
        } catch (e: SecurityException) {
            Log.w(TAG, "BLE permission missing", e)
        } catch (e: IllegalStateException) {
            Log.w(TAG, "BLE unavailable", e)
        }
    }

    @SuppressLint("MissingPermission")
    fun stop() {
        try {
            if (scanning) adapter?.bluetoothLeScanner?.stopScan(scanCallback)
            adapter?.bluetoothLeAdvertiser?.stopAdvertising(advertiseCallback)
        } catch (_: Exception) {
        }
        scanning = false
        advertising = null
    }
}
