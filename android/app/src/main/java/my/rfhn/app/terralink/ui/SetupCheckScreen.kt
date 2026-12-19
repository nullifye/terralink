package my.rfhn.app.terralink.ui

import android.Manifest
import android.app.NotificationManager
import android.bluetooth.BluetoothManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.location.LocationManager
import android.net.wifi.WifiManager
import android.os.Build
import android.os.SystemClock
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.BatteryChargingFull
import androidx.compose.material.icons.filled.Bluetooth
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Error
import androidx.compose.material.icons.filled.LocationOn
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.Notifications
import androidx.compose.material.icons.filled.NotificationsActive
import androidx.compose.material.icons.filled.PhoneAndroid
import androidx.compose.material.icons.filled.RemoveCircle
import androidx.compose.material.icons.filled.Sensors
import androidx.compose.material.icons.filled.Wifi
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import my.rfhn.app.terralink.ble.BleLinks
import my.rfhn.app.terralink.core.AlertCenter
import my.rfhn.app.terralink.core.BackgroundHealth
import my.rfhn.app.terralink.core.BackgroundHealth.appDetails
import my.rfhn.app.terralink.core.BackgroundHealth.openScreen
import my.rfhn.app.terralink.core.NodeRepository
import my.rfhn.app.terralink.core.OemBrand

/** Ready, missing but TerraLink works without it, or missing and it matters. */
private enum class Check { READY, OPTIONAL, NEEDED }

private class Item(
    val icon: ImageVector,
    val title: String,
    val state: Check,
    val detail: String,
    val fixLabel: String? = null,
    val fix: (() -> Unit)? = null,
)

/**
 * What TerraLink needs on this phone, what is ready, and a button to fix each thing that isn't.
 * Shown once after setup, and from Settings › Troubleshooting. Re-checks whenever it comes back
 * on screen (after a trip to system settings).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SetupCheckScreen(onDone: () -> Unit) {
    val ctx = LocalContext.current
    val conn by NodeRepository.connectivity.collectAsStateWithLifecycle()
    var tick by remember { mutableIntStateOf(0) }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    DisposableEffect(lifecycle) {
        val obs = LifecycleEventObserver { _, e ->
            if (e == Lifecycle.Event.ON_RESUME) {
                NodeRepository.refreshConnectivity()
                BackgroundHealth.refresh(ctx)
                tick++
            }
        }
        lifecycle.addObserver(obs)
        onDispose { lifecycle.removeObserver(obs) }
    }

    // A request that returns at once was never shown (denied for good): go to the app's settings.
    var askedAt by remember { mutableIntStateOf(0) }
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { granted ->
        val quick = SystemClock.uptimeMillis().toInt() - askedAt < 400
        if (quick && granted.values.any { !it }) openScreen(ctx, appDetails(ctx))
        tick++
    }
    fun request(perms: List<String>) {
        askedAt = SystemClock.uptimeMillis().toInt()
        ask.launch(perms.toTypedArray())
    }

    val items = remember(tick, conn) { checks(ctx, conn.address != null, ::request) { tick++ } }
    val missing = items.count { it.state != Check.READY }
    val brand = remember { OemBrand.current() }
    var guide by remember { mutableStateOf(false) }
    if (guide && brand != null) OemGuideSheet(brand) { guide = false }

    Scaffold(
        containerColor = tl.bg,
        contentWindowInsets = WindowInsets(0),
        topBar = {
            TopAppBar(
                windowInsets = WindowInsets(0),
                colors = TopAppBarDefaults.topAppBarColors(containerColor = tl.bg),
                navigationIcon = {
                    IconButton(onClick = onDone) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back", tint = tl.accent) }
                },
                title = { Text("Setup Check", fontWeight = FontWeight.SemiBold, color = tl.text) },
                actions = { TextButton(onClick = onDone) { Text("Done", color = tl.accent, fontWeight = FontWeight.SemiBold) } },
            )
        },
    ) { pad ->
        Column(Modifier.fillMaxSize().padding(pad).verticalScroll(rememberScrollState())) {
            Text(
                when {
                    missing == 0 -> "Everything TerraLink needs is ready."
                    items.any { it.state == Check.NEEDED } -> "TerraLink works now, but fix the items marked in orange so peers can reach you."
                    else -> "TerraLink is ready. The grey items are optional."
                },
                color = tl.secondary, fontSize = 15.sp,
                modifier = Modifier.padding(horizontal = 32.dp, vertical = 12.dp),
            )
            GroupCard {
                items.forEachIndexed { i, item ->
                    if (i > 0) RowDivider()
                    CheckRow(item)
                }
            }
            // Not one of the checks above: no app can read the phone maker's setting.
            if (brand != null) {
                SectionHeader("This phone")
                GroupCard {
                    ListRow(
                        Icons.Filled.PhoneAndroid, tl.accent, "Keep TerraLink running",
                        subtitle = "Extra background settings on ${brand.title}",
                        onClick = { guide = true },
                    ) { Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, null, tint = tl.secondary) }
                }
            }
            SectionFooter("Change any of these later in the phone's Settings. This check is in Settings › Troubleshooting.")
            Spacer(Modifier.height(24.dp))
        }
    }
}

@Composable
private fun CheckRow(item: Item) {
    Row(
        Modifier.fillMaxWidth().padding(start = 14.dp, end = 12.dp, top = 10.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        IconTile(item.icon, if (item.state == Check.READY) tl.green else if (item.state == Check.NEEDED) tl.orange else tl.secondary)
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(item.title, color = tl.text, fontSize = 16.sp, fontWeight = FontWeight.Medium)
                Spacer(Modifier.width(6.dp))
                val (mark, tint) = when (item.state) {
                    Check.READY -> Icons.Filled.CheckCircle to tl.green
                    Check.NEEDED -> Icons.Filled.Error to tl.orange
                    Check.OPTIONAL -> Icons.Filled.RemoveCircle to tl.secondary
                }
                Icon(mark, null, tint = tint, modifier = Modifier.size(16.dp))
            }
            Text(item.detail, color = tl.secondary, fontSize = 13.sp)
        }
        val fix = item.fix
        if (item.state != Check.READY && fix != null) {
            Spacer(Modifier.width(8.dp))
            Button(
                onClick = fix,
                shape = RoundedCornerShape(50),
                colors = ButtonDefaults.buttonColors(containerColor = tl.accent),
                contentPadding = androidx.compose.foundation.layout.PaddingValues(horizontal = 14.dp, vertical = 6.dp),
            ) { Text(item.fixLabel ?: "Fix", fontSize = 14.sp) }
        }
    }
}

private fun granted(ctx: Context, perm: String) =
    ContextCompat.checkSelfPermission(ctx, perm) == PackageManager.PERMISSION_GRANTED

private fun checks(ctx: Context, onNetwork: Boolean, request: (List<String>) -> Unit, recheck: () -> Unit): List<Item> = buildList {
    // Network: Wi-Fi, a hotspot or Wi-Fi Direct is fastest; Bluetooth carries messages and calls too.
    val wifiOn = runCatching { (ctx.applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager).isWifiEnabled }
        .getOrDefault(false)
    add(
        Item(
            Icons.Filled.Wifi, "Wi-Fi",
            if (onNetwork) Check.READY else Check.OPTIONAL,
            when {
                onNetwork -> "On a network: messages and calls go over Wi-Fi."
                wifiOn -> "Wi-Fi is on but not connected. Join a network or turn on the hotspot for the best range."
                else -> "Wi-Fi is off: messages and calls go over Bluetooth only, to phones nearby."
            },
            "Open",
        ) {
            openScreen(ctx, if (Build.VERSION.SDK_INT >= 29) Intent(Settings.Panel.ACTION_WIFI) else Intent(Settings.ACTION_WIFI_SETTINGS))
        },
    )

    // Bluetooth radio.
    val bt = ctx.getSystemService(Context.BLUETOOTH_SERVICE) as? BluetoothManager
    val btOn = runCatching { bt?.adapter?.isEnabled == true }.getOrDefault(false)
    add(
        when {
            bt?.adapter == null -> Item(Icons.Filled.Bluetooth, "Bluetooth", Check.OPTIONAL, "This phone has no Bluetooth.")
            btOn && BleLinks.supported -> Item(Icons.Filled.Bluetooth, "Bluetooth", Check.READY, "Finds nearby devices and carries messages without Wi-Fi.")
            btOn -> Item(Icons.Filled.Bluetooth, "Bluetooth", Check.READY, "Finds nearby devices. Messages over Bluetooth need Android 10 or newer.")
            else -> Item(
                Icons.Filled.Bluetooth, "Bluetooth", Check.NEEDED,
                "Bluetooth is off: nearby devices without Wi-Fi can't find or reach you.", "Turn On",
            ) { openScreen(ctx, Intent(Settings.ACTION_BLUETOOTH_SETTINGS)) }
        },
    )

    // Nearby devices: Bluetooth scanning and Wi-Fi Direct (location on older Android).
    val nearby = buildList {
        if (Build.VERSION.SDK_INT >= 31) {
            add(Manifest.permission.BLUETOOTH_SCAN)
            add(Manifest.permission.BLUETOOTH_ADVERTISE)
            add(Manifest.permission.BLUETOOTH_CONNECT)
        }
        if (Build.VERSION.SDK_INT >= 33) add(Manifest.permission.NEARBY_WIFI_DEVICES)
        else add(Manifest.permission.ACCESS_FINE_LOCATION)
    }
    val nearbyOk = nearby.all { granted(ctx, it) }
    val nearbyName = if (Build.VERSION.SDK_INT >= 31) "Nearby devices" else "Location"
    add(
        Item(
            if (Build.VERSION.SDK_INT >= 31) Icons.Filled.Sensors else Icons.Filled.LocationOn,
            nearbyName,
            if (nearbyOk) Check.READY else Check.NEEDED,
            if (nearbyOk) "Allowed: TerraLink can find phones over Bluetooth and Wi-Fi Direct."
            else "Needed to find phones over Bluetooth and Wi-Fi Direct.",
            "Allow",
        ) { request(nearby) },
    )

    // Before Android 12, Bluetooth scans also need location services switched on.
    if (Build.VERSION.SDK_INT < 31) {
        val lm = ctx.getSystemService(Context.LOCATION_SERVICE) as? LocationManager
        val locOn = lm != null && androidx.core.location.LocationManagerCompat.isLocationEnabled(lm)
        add(
            Item(
                Icons.Filled.LocationOn, "Location services",
                if (locOn) Check.READY else Check.NEEDED,
                if (locOn) "On: Bluetooth scans work." else "Off: this Android version can't scan for Bluetooth devices without it.",
                "Turn On",
            ) { openScreen(ctx, Intent(Settings.ACTION_LOCATION_SOURCE_SETTINGS)) },
        )
    }

    val mic = granted(ctx, Manifest.permission.RECORD_AUDIO)
    add(
        Item(
            Icons.Filled.Mic, "Microphone",
            if (mic) Check.READY else Check.OPTIONAL,
            if (mic) "Voice calls and walkie-talkie work." else "Needed only for voice calls and walkie-talkie.",
            "Allow",
        ) { request(listOf(Manifest.permission.RECORD_AUDIO)) },
    )

    val notifications = NotificationManagerCompat.from(ctx).areNotificationsEnabled() &&
        (Build.VERSION.SDK_INT < 33 || granted(ctx, Manifest.permission.POST_NOTIFICATIONS))
    add(
        Item(
            Icons.Filled.Notifications, "Notifications",
            if (notifications) Check.READY else Check.NEEDED,
            if (notifications) "Messages and calls alert you with the screen off."
            else "Without them you miss messages and calls while TerraLink is in the background.",
            "Allow",
        ) {
            if (Build.VERSION.SDK_INT >= 33 && !granted(ctx, Manifest.permission.POST_NOTIFICATIONS)) {
                request(listOf(Manifest.permission.POST_NOTIFICATIONS))
            } else {
                openScreen(ctx, Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, ctx.packageName))
            }
        },
    )

    // Only what Android tells: whether the owner stopped alarms in Do Not Disturb can't be read.
    val loud = AlertCenter.loud.value
    val silence = (ctx.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager)?.currentInterruptionFilter ==
        NotificationManager.INTERRUPTION_FILTER_NONE
    add(
        when {
            !loud -> Item(
                Icons.Filled.NotificationsActive, "Loud alerts", Check.OPTIONAL,
                "Off: Ring and SOS from people you trust arrive as ordinary notifications.", "Turn On",
            ) {
                AlertCenter.setLoud(true)
                recheck()
            }
            silence -> Item(
                Icons.Filled.NotificationsActive, "Loud alerts", Check.OPTIONAL,
                "Can't sound now: Total silence is on, and Android mutes every app in it.", "Open",
            ) { openScreen(ctx, Intent(Settings.ACTION_SOUND_SETTINGS)) }
            else -> Item(
                Icons.Filled.NotificationsActive, "Loud alerts", Check.READY,
                "People you trust can make this phone sound, even on silent. In Do Not Disturb, only if it lets alarms through.",
            )
        },
    )

    // Battery optimisation can stop the radio while the screen is off.
    val unrestricted = BackgroundHealth.unrestricted.value
    add(
        Item(
            Icons.Filled.BatteryChargingFull, "Battery optimisation",
            if (unrestricted) Check.READY else Check.NEEDED,
            if (unrestricted) "Off for TerraLink: peers can reach you with the screen off."
            else "On: Android may pause TerraLink with the screen off, and peers lose you.",
            "Turn Off",
        ) { BackgroundHealth.askUnrestricted(ctx) },
    )
}
