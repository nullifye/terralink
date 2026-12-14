package my.rfhn.app.terralink.core

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.Settings
import android.util.Log
import androidx.core.content.FileProvider
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.net.UnknownHostException

/**
 * Checks GitHub Releases for a newer TerraLink, downloads the APK for this device's ABI and hands it to the
 * system installer. Android itself refuses an update signed with a different key, so a tampered APK can't
 * replace the app.
 *
 * Only this checker contacts the internet; it sends nothing but a plain HTTPS request to the GitHub API.
 */
object Updater {
    const val REPO = "nullifye/terralink"
    private const val TAG = "TerraLinkUpdater"
    private const val API = "https://api.github.com/repos/$REPO/releases/latest"
    private const val CHECK_INTERVAL_MS = 24 * 60 * 60 * 1000L
    private const val PREFS = "updater"

    data class Release(
        val version: String,
        val notes: String,
        val pageUrl: String,
        val apkUrl: String,
        val apkName: String,
        val apkSize: Long,
    )

    sealed interface State {
        data object Idle : State
        data object Checking : State
        data class UpToDate(val latest: String) : State
        data class Available(val release: Release) : State
        data class Downloading(val release: Release, val progress: Float) : State
        data class Ready(val release: Release, val file: File) : State
        data class Failed(val message: String, val release: Release? = null) : State
    }

    private lateinit var app: Context
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private var job: Job? = null

    private val _state = MutableStateFlow<State>(State.Idle)
    val state: StateFlow<State> = _state

    private val _autoCheck = MutableStateFlow(true)
    val autoCheck: StateFlow<Boolean> = _autoCheck

    /** Version whose home-screen banner the user closed (still shown in Settings). */
    private val _dismissed = MutableStateFlow("")
    val dismissed: StateFlow<String> = _dismissed

    private val prefs get() = app.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    fun init(context: Context) {
        app = context.applicationContext
        _autoCheck.value = prefs.getBoolean("auto", true)
        _dismissed.value = prefs.getString("dismissed", "") ?: ""
    }

    val currentVersion: String get() = NodeRepository.appVersion

    fun setAutoCheck(enabled: Boolean) {
        _autoCheck.value = enabled
        prefs.edit().putBoolean("auto", enabled).apply()
        if (enabled) checkIfDue()
    }

    fun dismiss(version: String) {
        _dismissed.value = version
        prefs.edit().putString("dismissed", version).apply()
    }

    /** Quiet background check, at most every 24 h; failures (e.g. off-grid) are ignored. */
    fun checkIfDue() {
        if (!_autoCheck.value || job?.isActive == true) return
        if (_state.value !is State.Idle && _state.value !is State.UpToDate && _state.value !is State.Failed) return
        val last = prefs.getLong("lastCheck", 0)
        if (System.currentTimeMillis() - last < CHECK_INTERVAL_MS) {
            restoreCached()
            return
        }
        check(manual = false)
    }

    fun check(manual: Boolean = true) {
        if (job?.isActive == true) return
        job = scope.launch {
            if (manual) _state.value = State.Checking
            try {
                val release = withContext(Dispatchers.IO) { fetchLatest() }
                prefs.edit().putLong("lastCheck", System.currentTimeMillis()).putString("latestJson", release?.toJson()).apply()
                _state.value = stateFor(release)
                Log.i(TAG, "latest=${release?.version ?: "none"} current=$currentVersion -> ${_state.value::class.simpleName}")
            } catch (e: Exception) {
                Log.i(TAG, "check failed: $e")
                _state.value = if (manual) State.Failed(describe(e)) else State.Idle
            }
        }
    }

    fun download() {
        val release = when (val s = _state.value) {
            is State.Available -> s.release
            is State.Failed -> s.release ?: return
            is State.Ready -> s.release
            else -> return
        }
        if (job?.isActive == true) return
        job = scope.launch {
            _state.value = State.Downloading(release, 0f)
            try {
                val file = withContext(Dispatchers.IO) { fetchApk(release) }
                _state.value = State.Ready(release, file)
            } catch (e: Exception) {
                Log.w(TAG, "download failed", e)
                _state.value = State.Failed(describe(e), release)
            }
        }
    }

    /**
     * Opens the system installer. The first time, Android asks the user to allow TerraLink to install apps;
     * after allowing it, tap Install again.
     */
    fun install(context: Context) {
        val ready = _state.value as? State.Ready ?: return
        if (!context.packageManager.canRequestPackageInstalls()) {
            context.startActivity(
                Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:${context.packageName}"))
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            )
            return
        }
        val uri = FileProvider.getUriForFile(context, "${context.packageName}.updates", ready.file)
        context.startActivity(
            Intent(Intent.ACTION_VIEW)
                .setDataAndType(uri, "application/vnd.android.package-archive")
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK),
        )
    }

    fun canInstallPackages(context: Context): Boolean = context.packageManager.canRequestPackageInstalls()

    // -----------------------------------------------------------------------------------------------------

    private fun restoreCached() {
        if (_state.value !is State.Idle) return
        val json = prefs.getString("latestJson", null) ?: return
        runCatching { releaseFromJson(JSONObject(json)) }.getOrNull()?.let { _state.value = stateFor(it) }
    }

    private fun stateFor(release: Release?): State = when {
        release == null -> State.UpToDate(currentVersion)
        compareVersions(release.version, currentVersion) > 0 -> {
            // Keep a finished download across checks.
            val f = updateDir().resolve(release.apkName)
            if (f.isFile && f.length() == release.apkSize) State.Ready(release, f) else State.Available(release)
        }
        else -> State.UpToDate(release.version)
    }

    /** Latest published release with an APK for this device, or null if it has none. */
    private fun fetchLatest(): Release? {
        val conn = (URL(API).openConnection() as HttpURLConnection).apply {
            connectTimeout = 10_000
            readTimeout = 15_000
            setRequestProperty("Accept", "application/vnd.github+json")
            setRequestProperty("User-Agent", "TerraLink-Android")
        }
        try {
            when (conn.responseCode) {
                200 -> {}
                404 -> return null // no release published yet
                403, 429 -> throw IOException("GitHub is rate-limiting update checks; try again later")
                else -> throw IOException("GitHub returned HTTP ${conn.responseCode}")
            }
            val body = conn.inputStream.bufferedReader().use { it.readText() }
            return parseRelease(JSONObject(body))
        } finally {
            conn.disconnect()
        }
    }

    private fun parseRelease(o: JSONObject): Release? {
        val version = o.optString("tag_name").removePrefix("v").trim()
        if (version.isEmpty()) return null
        val assets = o.optJSONArray("assets") ?: return null
        val apks = (0 until assets.length()).map { assets.getJSONObject(it) }
            .filter { it.optString("name").endsWith(".apk") }
        // Prefer the device's primary ABI (arm64-v8a on 64-bit phones), then any it supports.
        val asset = Build.SUPPORTED_ABIS.firstNotNullOfOrNull { abi ->
            apks.firstOrNull { it.optString("name").endsWith("-$abi.apk") }
        } ?: return null
        return Release(
            version = version,
            notes = o.optString("body").trim(),
            pageUrl = o.optString("html_url"),
            apkUrl = asset.getString("browser_download_url"),
            apkName = asset.getString("name"),
            apkSize = asset.optLong("size", -1),
        )
    }

    private fun Release.toJson(): String = JSONObject()
        .put("version", version).put("notes", notes).put("pageUrl", pageUrl)
        .put("apkUrl", apkUrl).put("apkName", apkName).put("apkSize", apkSize).toString()

    private fun releaseFromJson(o: JSONObject) = Release(
        o.getString("version"), o.optString("notes"), o.optString("pageUrl"),
        o.getString("apkUrl"), o.getString("apkName"), o.optLong("apkSize", -1),
    )

    private fun updateDir(): File = File(app.cacheDir, "updates").apply { mkdirs() }

    private suspend fun fetchApk(release: Release): File {
        val dir = updateDir()
        dir.listFiles()?.filter { it.name != release.apkName }?.forEach { it.delete() }
        val target = File(dir, release.apkName)
        val part = File(dir, release.apkName + ".part")
        val conn = (URL(release.apkUrl).openConnection() as HttpURLConnection).apply {
            connectTimeout = 15_000
            readTimeout = 30_000
            instanceFollowRedirects = true
            setRequestProperty("User-Agent", "TerraLink-Android")
        }
        try {
            if (conn.responseCode != 200) throw IOException("Download failed (HTTP ${conn.responseCode})")
            val total = conn.contentLengthLong.takeIf { it > 0 } ?: release.apkSize
            var done = 0L
            var lastEmit = 0L
            conn.inputStream.use { input ->
                part.outputStream().use { out ->
                    val buf = ByteArray(64 * 1024)
                    while (true) {
                        val n = input.read(buf)
                        if (n < 0) break
                        out.write(buf, 0, n)
                        done += n
                        val now = System.currentTimeMillis()
                        if (total > 0 && now - lastEmit > 150) {
                            lastEmit = now
                            val p = (done.toFloat() / total).coerceIn(0f, 1f)
                            withContext(Dispatchers.Main) { _state.value = State.Downloading(release, p) }
                        }
                    }
                }
            }
            if (release.apkSize > 0 && part.length() != release.apkSize) throw IOException("Download was incomplete")
        } finally {
            conn.disconnect()
        }
        // Sanity-check before offering it: right package, right version. (Android checks the signature.)
        val info = app.packageManager.getPackageArchiveInfo(part.path, 0)
        if (info?.packageName != app.packageName || info.versionName != release.version) {
            part.delete()
            throw IOException("The downloaded file isn't TerraLink ${release.version}")
        }
        target.delete()
        if (!part.renameTo(target)) throw IOException("Could not save the update")
        return target
    }

    private fun describe(e: Exception): String = when (e) {
        is UnknownHostException -> "No internet connection. Updates need internet; messaging doesn't."
        is java.net.SocketTimeoutException -> "GitHub didn't answer in time"
        else -> e.message ?: e.javaClass.simpleName
    }

    /** Compares dotted numeric versions ("0.4.10" > "0.4.9"); missing parts count as 0. */
    fun compareVersions(a: String, b: String): Int {
        fun parts(v: String) = v.removePrefix("v").split('.', '-', '+').map { p -> p.takeWhile { it.isDigit() }.toIntOrNull() ?: 0 }
        val x = parts(a)
        val y = parts(b)
        for (i in 0 until maxOf(x.size, y.size)) {
            val c = (x.getOrElse(i) { 0 }).compareTo(y.getOrElse(i) { 0 })
            if (c != 0) return c
        }
        return 0
    }
}
