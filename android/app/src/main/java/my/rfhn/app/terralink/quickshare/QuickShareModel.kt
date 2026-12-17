package my.rfhn.app.terralink.quickshare

import android.annotation.SuppressLint
import android.content.Context
import android.content.SharedPreferences
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import androidx.core.content.edit
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import my.rfhn.app.terralink.service.Notifications
import my.rfhn.app.terralink.service.QuickShareService
import org.json.JSONArray
import org.json.JSONObject
import uniffi.terralink_core.QuickShare
import uniffi.terralink_core.QuickShareDevice
import uniffi.terralink_core.QuickShareEvent
import uniffi.terralink_core.QuickShareEvents
import uniffi.terralink_core.QuickShareException
import uniffi.terralink_core.QuickShareFile
import uniffi.terralink_core.QuickShareKind
import uniffi.terralink_core.quickShareServiceType

/** CONNECTING: looking for the way to the other device; ASKING: the receiving person is being asked. */
enum class ShareStep { CONNECTING, ASKING, MOVING, DONE, FAILED }

data class ShareTransfer(
    val id: ULong,
    val sending: Boolean,
    val device: String,
    val kind: QuickShareKind,
    val files: List<QuickShareFile>,
    val total: Long,
    val step: ShareStep,
    val code: String? = null,
    /** Why it failed. */
    val why: String = "",
    val doneBytes: Long = 0,
    val bytesPerSec: Long = 0,
    /** Received files, where they were saved. */
    val saved: List<String> = emptyList(),
) {
    val active get() = step == ShareStep.CONNECTING || step == ShareStep.ASKING || step == ShareStep.MOVING
}

/** Kept apart from chats, on this phone only. */
data class ShareRecord(
    val date: Long,
    val sent: Boolean,
    val device: String,
    val files: List<String>,
    val bytes: Long,
    /** Null when it went well. */
    val problem: String?,
    val saved: List<String>,
)

data class ShareState(
    val name: String = "",
    /** When this phone stops being visible (wall clock), or null while it isn't. */
    val receivingUntil: Long? = null,
    val picked: List<PickedFile> = emptyList(),
    val devices: List<QuickShareDevice> = emptyList(),
    val code: List<List<Boolean>>? = null,
    val transfer: ShareTransfer? = null,
    /** A sending is being set up. */
    val starting: Boolean = false,
    val history: List<ShareRecord> = emptyList(),
    val problem: String? = null,
) {
    val busy get() = starting || transfer?.active == true

    /** Someone is waiting for Accept or Decline. */
    val request get() = transfer?.takeIf { !it.sending && it.step == ShareStep.ASKING }

    /** The phone has to stay awake and keep the app running. */
    val needsService get() = receivingUntil != null || busy
}

/** "a file" or "3 files". */
fun fileCount(n: Int) = if (n == 1) "a file" else "$n files"

/**
 * Quick Share: files to and from any nearby device that has it. Separate from NodeRepository on
 * purpose: it knows no peers, contacts or chats, and works with the radio stopped. The same steps
 * as the Mac's QuickShareModel. Everything here runs on the main thread.
 */
@SuppressLint("StaticFieldLeak") // holds the application context
object QuickShareModel {
    private const val VISIBLE_MS = 10 * 60_000L
    private const val MAX_HISTORY = 50
    private const val KEY_NAME = "name"
    private const val KEY_HISTORY = "history"

    private lateinit var ctx: Context
    private lateinit var prefs: SharedPreferences
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val main = Handler(Looper.getMainLooper())

    private val _state = MutableStateFlow(ShareState())
    val state: StateFlow<ShareState> = _state.asStateFlow()
    private val now get() = _state.value

    private val share by lazy { QuickShare(Events) }
    private val net by lazy { QuickShareNet(ctx, quickShareServiceType(), ::servicesChanged) }
    private var announced = emptyList<QuickShareNet.Service>()
    private var services = emptyMap<String, QuickShareNet.Service>()
    private var offTimer: Job? = null
    /** Time is up, but files are still arriving. */
    private var stopAfterTransfer = false
    /** Events of a sending can arrive before its id does. */
    private val early = mutableListOf<Pair<ULong, QuickShareEvent>>()
    private var appVisible = false
    private var serviceAsked = false

    /** Hands events from Quick Share's threads to the main thread, in order. */
    private object Events : QuickShareEvents {
        override fun onEvent(id: ULong, event: QuickShareEvent) {
            main.post { handle(id, event) }
        }
    }

    fun init(context: Context) {
        ctx = context.applicationContext
        prefs = ctx.getSharedPreferences("quick_share", Context.MODE_PRIVATE)
        _state.value = ShareState(name = prefs.getString(KEY_NAME, null) ?: defaultName(), history = loadHistory())
    }

    /** With the app's name, because the phone's own Quick Share may be listed as well. */
    private fun defaultName(): String {
        val phone = Settings.Global.getString(ctx.contentResolver, Settings.Global.DEVICE_NAME)?.takeIf { it.isNotBlank() } ?: Build.MODEL
        return "${phone.take(45)} · TerraLink"
    }

    fun rename(new: String) {
        val clean = new.trim().take(60)
        prefs.edit { if (clean.isEmpty()) remove(KEY_NAME) else putString(KEY_NAME, clean) }
        _state.update { it.copy(name = clean.ifEmpty { defaultName() }) }
        if (now.receivingUntil != null && !now.busy) startReceiving()
    }

    /** The app came to the front or left it. Looking for devices pauses while nobody is looking. */
    fun setAppVisible(visible: Boolean) {
        appVisible = visible
        // The app asks now.
        if (visible) Notifications.cancelShareRequest(ctx)
        look()
    }

    fun problemSeen() = _state.update { it.copy(problem = null) }

    private fun problem(text: String) = _state.update { it.copy(problem = text) }

    private fun words(e: Throwable) =
        (e as? QuickShareException)?.message?.takeIf { it.isNotBlank() } ?: "Something went wrong. Try again."

    // ---- Receiving ----

    fun setReceiving(on: Boolean) = if (on) startReceiving() else stopReceiving()

    private fun startReceiving() {
        val at = runCatching {
            if (Build.VERSION.SDK_INT >= 29) share.startReceivingInto(now.name, DownloadsStorage(ctx))
            else share.startReceiving(now.name, QuickShareFiles.oldDownloads())
        }.getOrElse {
            stopReceiving()
            return problem(words(it))
        }
        net.announce(at.serviceName, at.txt, at.port.toInt()) {
            stopReceiving()
            problem("Something went wrong. Try again.")
        }
        stopAfterTransfer = false
        _state.update { it.copy(receivingUntil = System.currentTimeMillis() + VISIBLE_MS) }
        offTimer?.cancel()
        offTimer = scope.launch {
            delay(VISIBLE_MS)
            timeIsUp()
        }
        keepRunning()
    }

    private fun timeIsUp() {
        val t = now.transfer
        if (t == null || !t.active || t.sending) return stopReceiving()
        // Nobody new can find this phone, but the files on their way still arrive.
        net.withdraw()
        _state.update { it.copy(receivingUntil = null) }
        stopAfterTransfer = true
    }

    private fun stopReceiving() {
        offTimer?.cancel()
        offTimer = null
        stopAfterTransfer = false
        _state.update { it.copy(receivingUntil = null) }
        net.withdraw()
        share.stopReceiving()
    }

    fun answer(accept: Boolean) {
        now.request?.let { share.answer(it.id, accept) }
        Notifications.cancelShareRequest(ctx)
    }

    // ---- Sending ----

    fun pick(uris: List<Uri>) {
        if (uris.isEmpty()) return
        scope.launch {
            val fresh = uris.filter { u -> now.picked.none { it.uri == u } }
            val found = withContext(Dispatchers.IO) { fresh.map { QuickShareFiles.describe(ctx, it) } }
            if (null in found) problem("A file couldn't be read.")
            val (fits, large) = found.filterNotNull().partition { it.size <= QuickShareFiles.MAX_BYTES }
            large.firstOrNull()?.let { problem("${it.name} is too large. Files can be up to 4 GB each.") }
            setPicked(now.picked + fits)
        }
    }

    fun unpick(file: PickedFile) = setPicked(now.picked - file)

    /** With files to send, this looks for devices and shows a code; without, it does neither. */
    private fun setPicked(files: List<PickedFile>) {
        _state.update { it.copy(picked = files) }
        if (files.isEmpty()) {
            share.forgetCode()
            announced = emptyList()
            services = emptyMap()
            _state.update { it.copy(devices = emptyList(), code = null) }
        } else if (now.code == null) {
            renewCode()
        }
        look()
    }

    private fun look() {
        if (appVisible && now.picked.isNotEmpty()) {
            net.search()
        } else if (net.searching) {
            net.stopSearch()
            announced = emptyList()
            services = emptyMap()
            _state.update { it.copy(devices = emptyList()) }
        }
    }

    private fun renewCode() {
        runCatching { share.newCode() }
            .onSuccess { c ->
                _state.update { it.copy(code = c) }
                // A device that scanned the last code hasn't scanned this one.
                servicesChanged(announced)
            }
            .onFailure { problem(words(it)) }
    }

    private fun servicesChanged(all: List<QuickShareNet.Service>) {
        announced = all
        val seen = all.mapNotNull { s -> share.nearby(s.name, s.txt)?.let { it to s } }
        services = seen.associate { (d, s) -> d.id to s }
        _state.update { it.copy(devices = seen.map { p -> p.first }.sortedBy { d -> d.name.lowercase() }) }
        // Scanning the code is the choice of device.
        now.devices.firstOrNull { it.scanned }?.let { if (!now.busy) send(it) }
    }

    fun send(device: QuickShareDevice) {
        val to = services[device.id]?.to ?: return
        val files = now.picked
        if (files.isEmpty() || now.busy) return
        _state.update { it.copy(starting = true) }
        scope.launch {
            // Online files may have to be fetched first.
            val open = withContext(Dispatchers.IO) { QuickShareFiles.open(ctx, files) }
            if (open == null) {
                problem("A file couldn't be read.")
            } else {
                runCatching { share.sendOpenFiles(now.name, to, open, device.scanned) }
                    .onSuccess { id ->
                        val list = open.map { QuickShareFile(it.name, it.size) }
                        val t = ShareTransfer(id, true, device.name, device.kind, list, list.sumOf { it.size.toLong() }, ShareStep.CONNECTING)
                        _state.update { it.copy(transfer = t) }
                    }
                    .onFailure { problem(words(it)) }
            }
            // A code is for one sending, also so that a failed one isn't tried again by itself.
            renewCode()
            _state.update { it.copy(starting = false) }
            keepRunning()
            val waiting = early.toList()
            early.clear()
            waiting.forEach { (id, e) -> handle(id, e) }
        }
    }

    fun cancel() {
        now.transfer?.takeIf { it.active }?.let { share.cancel(it.id) }
    }

    fun dismissTransfer() {
        if (!now.busy) _state.update { it.copy(transfer = null) }
    }

    // ---- Events ----

    private fun handle(id: ULong, e: QuickShareEvent) {
        if (now.starting) {
            early += id to e
            return
        }
        if (e is QuickShareEvent.Request) {
            val t = ShareTransfer(id, false, e.device, e.kind, e.files, e.total.toLong(), ShareStep.ASKING, code = e.code)
            _state.update { it.copy(transfer = t) }
            if (!appVisible) Notifications.showShareRequest(ctx, "${e.device} wants to send you ${fileCount(e.files.size)}.")
            keepRunning()
            return
        }
        val t = now.transfer?.takeIf { it.id == id } ?: return
        val next = when (e) {
            is QuickShareEvent.Request -> return
            is QuickShareEvent.Code -> t.copy(code = e.code, step = ShareStep.ASKING)
            is QuickShareEvent.Accepted -> t.copy(step = ShareStep.MOVING)
            is QuickShareEvent.Progress -> t.copy(doneBytes = e.done.toLong(), bytesPerSec = e.bytesPerSec.toLong())
            is QuickShareEvent.FileSaved -> t.copy(saved = t.saved + e.place)
            is QuickShareEvent.Finished -> t.copy(step = ShareStep.DONE)
            is QuickShareEvent.Failed -> t.copy(step = ShareStep.FAILED, why = e.why)
        }
        _state.update { it.copy(transfer = next) }
        if (e is QuickShareEvent.FileSaved && QuickShareFiles.savesByPath) {
            QuickShareFiles.addToLibrary(ctx, e.place) { address -> main.post { moved(e.place, address) } }
        }
        if (!next.active) ended(next)
    }

    /** A saved file has a new address. */
    private fun moved(from: String, to: String) {
        fun List<String>.fixed() = map { if (it == from) to else it }
        _state.update { s ->
            s.copy(transfer = s.transfer?.let { it.copy(saved = it.saved.fixed()) }, history = s.history.map { it.copy(saved = it.saved.fixed()) })
        }
        saveHistory()
    }

    private fun ended(t: ShareTransfer) {
        val record = ShareRecord(
            System.currentTimeMillis(), t.sending, t.device, t.files.map { it.name }, t.total,
            t.why.takeIf { t.step == ShareStep.FAILED }, t.saved,
        )
        _state.update { it.copy(history = (listOf(record) + it.history).take(MAX_HISTORY)) }
        saveHistory()
        Notifications.cancelShareRequest(ctx)
        if (t.sending && t.step == ShareStep.DONE) setPicked(emptyList())
        if (stopAfterTransfer) stopReceiving()
    }

    // ---- History ----

    fun clearHistory() {
        _state.update { it.copy(history = emptyList()) }
        saveHistory()
    }

    private fun saveHistory() {
        val list = JSONArray()
        now.history.forEach { r ->
            list.put(
                JSONObject().put("date", r.date).put("sent", r.sent).put("device", r.device).put("files", JSONArray(r.files))
                    .put("bytes", r.bytes).put("saved", JSONArray(r.saved)).apply { r.problem?.let { put("problem", it) } },
            )
        }
        prefs.edit { putString(KEY_HISTORY, list.toString()) }
    }

    private fun loadHistory(): List<ShareRecord> = runCatching {
        val list = JSONArray(prefs.getString(KEY_HISTORY, "[]"))
        fun strings(a: JSONArray) = List(a.length()) { a.getString(it) }
        List(list.length()) { i ->
            val o = list.getJSONObject(i)
            ShareRecord(
                o.getLong("date"), o.getBoolean("sent"), o.getString("device"), strings(o.getJSONArray("files")),
                o.getLong("bytes"), if (o.has("problem")) o.getString("problem") else null, strings(o.getJSONArray("saved")),
            )
        }
    }.getOrDefault(emptyList())

    // ---- Files that arrived ----

    fun showFiles(from: Context, places: List<String>) {
        scope.launch {
            val there = withContext(Dispatchers.IO) { places.any { QuickShareFiles.exists(ctx, it) } }
            if (!there || !QuickShareFiles.showDownloads(from)) problem("The files aren't in that folder any more.")
        }
    }

    fun openFile(from: Context, place: String, name: String) {
        scope.launch {
            val there = withContext(Dispatchers.IO) { QuickShareFiles.exists(ctx, place) }
            // No app for this kind of file: show where it is.
            if (!there || !QuickShareFiles.view(from, place, name)) showFiles(from, listOf(place))
        }
    }

    // ---- System ----

    /** Starts the service that keeps the phone awake and the app running. It stops by itself. */
    private fun keepRunning() {
        if (now.needsService && !serviceAsked) serviceAsked = QuickShareService.start(ctx)
    }

    fun serviceStopped() {
        serviceAsked = false
        keepRunning()
    }

    /** "Stop radio & quit", after asking. */
    fun shutdown() {
        setPicked(emptyList())
        stopReceiving()
        scope.launch(Dispatchers.IO) { share.shutDown() }
    }
}
