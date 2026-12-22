package my.rfhn.app.terralink.core

import android.annotation.SuppressLint
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.provider.Settings
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/** Whether Android lets TerraLink run with the screen off, and how to fix it when it doesn't. */
object BackgroundHealth {
    private const val HIDE_FOR_MS = 7L * 24 * 3600 * 1000
    private const val PREF_HIDDEN_UNTIL = "battery_banner_hidden_until"
    private const val PREF_GUIDE_SHOWN = "oem_guide_shown"
    private const val PREF_STOP_SEEN = "system_stop_seen"

    private val _unrestricted = MutableStateFlow(true)
    /** Battery optimisation is off for TerraLink. */
    val unrestricted: StateFlow<Boolean> = _unrestricted.asStateFlow()

    private val _hidden = MutableStateFlow(false)
    /** The user closed the home-screen banner less than a week ago. */
    val bannerHidden: StateFlow<Boolean> = _hidden.asStateFlow()

    private val _guideDue = MutableStateFlow(false)
    /** The battery prompt was just accepted on a phone whose maker has its own switch too. */
    val guideDue: StateFlow<Boolean> = _guideDue.asStateFlow()

    private val _stoppedAt = MutableStateFlow<Long?>(null)
    /** When the phone's system stopped TerraLink, if that is why the guide is due. */
    val stoppedAt: StateFlow<Long?> = _stoppedAt.asStateFlow()

    private var checked = false

    private fun prefs(ctx: Context) = ctx.getSharedPreferences("terralink", Context.MODE_PRIVATE)

    /** At launch and whenever the app comes back on screen. */
    fun refresh(ctx: Context) {
        val before = _unrestricted.value
        val pm = ctx.getSystemService(Context.POWER_SERVICE) as PowerManager
        val now = pm.isIgnoringBatteryOptimizations(ctx.packageName)
        _unrestricted.value = now
        _hidden.value = System.currentTimeMillis() < prefs(ctx).getLong(PREF_HIDDEN_UNTIL, 0)
        if (checked && now && !before && OemBrand.current() != null && !prefs(ctx).getBoolean(PREF_GUIDE_SHOWN, false)) {
            prefs(ctx).edit().putBoolean(PREF_GUIDE_SHOWN, true).apply()
            _guideDue.value = true
        }
        // The phone's system stopped TerraLink since it was last open: show the guide again.
        if (OemBrand.current() != null) {
            val stop = ServiceLog.lastSystemStop(ctx)
            if (stop != null && stop > prefs(ctx).getLong(PREF_STOP_SEEN, 0)) {
                prefs(ctx).edit().putLong(PREF_STOP_SEEN, stop).apply()
                _stoppedAt.value = stop
                _guideDue.value = true
            }
        }
        checked = true
    }

    fun hideBanner(ctx: Context) {
        prefs(ctx).edit().putLong(PREF_HIDDEN_UNTIL, System.currentTimeMillis() + HIDE_FOR_MS).apply()
        _hidden.value = true
    }

    fun guideClosed() {
        _guideDue.value = false
        _stoppedAt.value = null
    }

    /** Android's own "let this app run in the background" prompt, or its settings list. */
    @SuppressLint("BatteryLife")
    fun askUnrestricted(ctx: Context) {
        val direct = Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:${ctx.packageName}"))
        if (!openScreen(ctx, direct)) openScreen(ctx, Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS))
    }

    fun appDetails(ctx: Context) =
        Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:${ctx.packageName}"))

    /** Starts a settings screen; false when this phone has none for it. */
    fun openScreen(ctx: Context, intent: Intent): Boolean = try {
        ctx.startActivity(intent)
        true
    } catch (_: ActivityNotFoundException) {
        false
    } catch (_: SecurityException) {
        false
    }
}

/**
 * Phone makers that stop background apps on top of Android's own battery setting. `screens` are
 * their autostart or battery pages (package to activity), most likely first. They are
 * undocumented and move between versions, so the app's info page is the fallback, and nothing
 * can tell an app whether the switch is on.
 */
enum class OemBrand(val title: String, private val names: List<String>, val steps: List<String>, val screens: List<Pair<String, String>>) {
    XIAOMI(
        "Xiaomi, Redmi and POCO", listOf("xiaomi", "redmi", "poco"),
        listOf("Turn on Autostart for TerraLink.", "In the app's battery saver setting, choose No restrictions.", "In Recents, hold TerraLink and lock it."),
        listOf("com.miui.securitycenter" to "com.miui.permcenter.autostart.AutoStartManagementActivity"),
    ),
    OPPO(
        "OPPO, realme and OnePlus", listOf("oppo", "realme", "oneplus"),
        listOf("Turn on Auto launch for TerraLink.", "In the app's battery usage, allow background activity.", "In Recents, open TerraLink's menu and lock it."),
        listOf(
            "com.oplus.battery" to "com.oplus.startupapp.view.StartupAppListActivity",
            "com.coloros.safecenter" to "com.coloros.safecenter.permission.startup.StartupAppListActivity",
            "com.coloros.safecenter" to "com.coloros.safecenter.startupapp.StartupAppListActivity",
            "com.oppo.safe" to "com.oppo.safe.permission.startup.StartupAppListActivity",
            "com.oneplus.security" to "com.oneplus.security.chainlaunch.view.ChainLaunchAppListActivity",
        ),
    ),
    VIVO(
        "vivo and iQOO", listOf("vivo", "iqoo"),
        listOf("Turn on Autostart for TerraLink.", "In the battery settings, allow high background power use for TerraLink."),
        listOf(
            "com.vivo.permissionmanager" to "com.vivo.permissionmanager.activity.BgStartUpManagerActivity",
            "com.iqoo.secure" to "com.iqoo.secure.ui.phoneoptimize.BgStartUpManager",
        ),
    ),
    HUAWEI(
        "Huawei and Honor", listOf("huawei", "honor"),
        listOf("In App launch, switch TerraLink to Manage manually.", "Allow Auto-launch, Secondary launch and Run in background.",
            "In Recents, pull TerraLink's card down to lock it. Clearing Recents closes apps that aren't locked.",
        ),
        listOf(
            "com.huawei.systemmanager" to "com.huawei.systemmanager.startupmgr.ui.StartupNormalAppListActivity",
            "com.hihonor.systemmanager" to "com.hihonor.systemmanager.startupmgr.ui.StartupNormalAppListActivity",
            "com.huawei.systemmanager" to "com.huawei.systemmanager.optimize.process.ProtectActivity",
        ),
    ),
    SAMSUNG(
        "Samsung", listOf("samsung"),
        listOf("Open Background usage limits.", "Add TerraLink to Never sleeping apps (or Never auto sleeping apps)."),
        listOf(
            "com.samsung.android.lool" to "com.samsung.android.sm.ui.battery.BatteryActivity",
            "com.samsung.android.lool" to "com.samsung.android.sm.battery.ui.BatteryActivity",
        ),
    );

    /** Opens the maker's page, or this app's info page. */
    fun open(ctx: Context) {
        val opened = screens.any { (pkg, activity) ->
            BackgroundHealth.openScreen(ctx, Intent().setClassName(pkg, activity))
        }
        if (!opened) BackgroundHealth.openScreen(ctx, BackgroundHealth.appDetails(ctx))
    }

    companion object {
        /** Null for makers without such a setting (Pixel and others). */
        fun of(manufacturer: String, brand: String): OemBrand? {
            val has = listOf(manufacturer.trim().lowercase(), brand.trim().lowercase())
            return entries.firstOrNull { o -> o.names.any { it in has } }
        }

        fun current(): OemBrand? = of(Build.MANUFACTURER.orEmpty(), Build.BRAND.orEmpty())
    }
}
