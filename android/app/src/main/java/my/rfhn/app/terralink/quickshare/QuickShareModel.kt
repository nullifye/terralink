package my.rfhn.app.terralink.quickshare

import android.annotation.SuppressLint
import android.content.ClipData
import android.content.Context
import android.content.SharedPreferences
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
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
import uniffi.terralink_core.QuickShareText
import uniffi.terralink_core.quickShareDescribe
import uniffi.terralink_core.quickShareMaxText
import uniffi.terralink_core.quickShareServiceType

/** CONNECTING: looking for the way to the other device; ASKING: the receiving person is being asked. */
enum class ShareStep { CONNECTING, ASKING, MOVING, DONE, FAILED }

/** A received file and where it was saved. */
data class SavedFile(val name: String, val place: String)

data class ShareTransfer(
    val id: ULong,
    val sending: Boolean,
    val device: String,
    /** Sending: to find it again for another try. */
    val deviceId: String = "",
    /** Sending: what was picked. */
    val sources: List<PickedFile> = emptyList(),
    val kind: QuickShareKind,
    /** Empty for a text. */
    val files: List<QuickShareFile>,
    /** What may be said of a text before it is accepted; null for files. */
    val text: QuickShareText? = null,
    /** The text itself. Receiving: once it is here. */
    val content: String? = null,
    val total: Long,
    val step: ShareStep,
    val code: String? = null,
    /** Why it failed. */
    val why: String = "",
    /** It failed on the way between the devices: better Wi-Fi may help. */
    val network: Boolean = false,
    /** This phone is on 2.4 GHz Wi-Fi. */
    val slowWifi: Boolean = false,
    val doneBytes: Long = 0,
    val bytesPerSec: Long = 0,
    val saved: List<SavedFile> = emptyList(),
) {
    val active get() = step == ShareStep.CONNECTING || step == ShareStep.ASKING || step == ShareStep.MOVING

    /** 0 to 100. */
    val percent get() = (doneBytes * 100 / total.coerceAtLeast(1)).toInt().coerceIn(0, 100)

    /** How many of the files are complete: they come one after another. */
    val filesDone: Int
        get() {
            if (!sending) return saved.size
            var end = 0L
            return files.count { f ->
                end += f.size.toLong()
                doneBytes > 0 && doneBytes >= end
            }
        }
}

/** Kept apart from chats, on this phone only. `files` says only what kind of text a text was. */
data class ShareRecord(
    val date: Long,
    val sent: Boolean,
    val device: String,
    val files: List<String>,
    val bytes: Long,
    /** Null when it went well. */
    val problem: String?,
    val saved: List<String>,
    /** Sent files, to send them again. */
    val sources: List<String>,
    /** Never saved, as copied text is often a password: gone when the app closes. */
    val text: String? = null,
)

data class ShareState(
    val name: String = "",
    /** When this phone stops being visible (wall clock), or null while it isn't. */
    val receivingUntil: Long? = null,
    /** How long that was when it was last set, for the ring. */
    val receivingFor: Long = 1,
    val picked: List<PickedFile> = emptyList(),
    /** A text to send, instead of files. */
    val pickedText: String? = null,
    val devices: List<QuickShareDevice> = emptyList(),
    val code: List<List<Boolean>>? = null,
    val transfer: ShareTransfer? = null,
    /** A sending is being set up. */
    val starting: Boolean = false,
    val history: List<ShareRecord> = emptyList(),
    val problem: String? = null,
) {
    val busy get() = starting || transfer?.active == true

    /** There is something to send. */
    val ready get() = picked.isNotEmpty() || pickedText != null

    /** Someone is waiting for Accept or Decline. */
    val request get() = transfer?.takeIf { !it.sending && it.step == ShareStep.ASKING }

    /** The phone has to stay awake and keep the app running. */
    val needsService get() = receivingUntil != null || busy
}

/** "a file" or "3 files". */
fun fileCount(n: Int) = if (n == 1) "a file" else "$n files"

/** What someone wants to send: "a link", "some text" or "3 files". */
fun whatIsSent(t: ShareTransfer) = when (t.text?.link) {
    true -> "a link"
    false -> "some text"
    null -> fileCount(t.files.size)
}

/** "Link · github.com" or "Text · 240 characters": nothing of what it says. */
fun textLabel(text: String) = quickShareDescribe(text).let { "${if (it.link) "Link" else "Text"} · ${it.title}" }

/** What a transfer was about, in a few words. */
fun summary(t: ShareTransfer): String = when {
    t.content != null -> textLabel(t.content)
    t.text?.link == true -> "Link · ${t.text.title}"
    // Other apps announce a text by how it starts, which stays off this phone if it was declined.
    t.text != null -> "Text"
    else -> fileNames(t.files.map { it.name })
}

/** "a.jpg" or "a.jpg and 2 more". */
fun fileNames(names: List<String>): String = when (names.size) {
    0 -> "No files"
    1 -> names[0]
    else -> "${names[0]} and ${names.size - 1} more"
}

/** For the screen; null while the speed isn't known yet. The same words in every app. */
fun timeLeft(t: ShareTransfer): String? {
    if (t.bytesPerSec <= 0) return null
    val seconds = (t.total - t.doneBytes).coerceAtLeast(0) / t.bytesPerSec
    return when {
        seconds < 5 -> "A few seconds left"
        seconds < 55 -> "About ${(seconds + 4) / 5 * 5} seconds left"
        seconds < 90 -> "About a minute left"
        seconds < 3600 -> "About ${(seconds + 30) / 60} minutes left"
        else -> "More than an hour left"
    }
}

/**
 * Quick Share: files and copied text to and from any nearby device that has it. Separate from NodeRepository on
 * purpose: it knows no peers, contacts or chats, and works with the radio stopped. The same steps
 * as the Mac's QuickShareModel. Everything here runs on the main thread.
 */
@SuppressLint("StaticFieldLeak") // holds the application context
object QuickShareModel {
    private const val VISIBLE_MS = 10 * 60_000L
    private const val MAX_VISIBLE_MS = 60 * 60_000L
    private const val MAX_HISTORY = 50
    /** A device found by Bluetooth may still turn up on the Wi-Fi, which is quicker to start. */
    private const val WIFI_FIRST_MS = 3_000L
    private const val KEY_NAME = "name"
    private const val KEY_HISTORY = "history"
    /** A received text until "Done", because Android may close the app before anyone has seen it. */
    private const val KEY_UNREAD = "unread"

    private lateinit var ctx: Context
    private lateinit var prefs: SharedPreferences
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val main = Handler(Looper.getMainLooper())

    private val _state = MutableStateFlow(ShareState())
    val state: StateFlow<ShareState> = _state.asStateFlow()
    private val now get() = _state.value

    private val share by lazy { QuickShare(Events) }
    private val net by lazy { QuickShareNet(ctx, quickShareServiceType(), ::servicesChanged) }
    private val ble by lazy { QuickShareBle(ctx, { share }, { now.busy }, ::devicesChanged) }
    private var announced = emptyList<QuickShareNet.Service>()
    private var services = emptyMap<String, QuickShareNet.Service>()
    private var offTimer: Job? = null
    /** Time is up, but files are still arriving. */
    private var stopAfterTransfer = false
    /** Cancelled or declined here: nothing to tell the person who did it. */
    private var endedHere = false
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
        _state.value = ShareState(name = prefs.getString(KEY_NAME, null) ?: defaultName(), history = loadHistory(), transfer = loadUnread())
        scope.launch(Dispatchers.IO) { QuickShareWifi.cleanUp(ctx) }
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
        // The app asks now, or no longer does.
        if (visible) Notifications.cancelShareRequest(ctx) else now.request?.let(::notifyRequest)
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
        ble.listen()
        stopAfterTransfer = false
        // Under a new name, the time goes on.
        if (now.receivingUntil == null) visibleFor(VISIBLE_MS)
        keepRunning()
    }

    private fun visibleFor(ms: Long) {
        _state.update { it.copy(receivingUntil = System.currentTimeMillis() + ms, receivingFor = ms) }
        offTimer?.cancel()
        offTimer = scope.launch {
            delay(ms)
            timeIsUp()
        }
    }

    /** "Add 10 minutes", up to an hour in all. */
    fun addTime() {
        val until = now.receivingUntil ?: return
        visibleFor((until - System.currentTimeMillis() + VISIBLE_MS).coerceIn(VISIBLE_MS, MAX_VISIBLE_MS))
    }

    private fun timeIsUp() {
        val t = now.transfer
        if (t == null || !t.active || t.sending) return stopReceiving()
        // Nobody new can find this phone, but the files on their way still arrive.
        net.withdraw()
        ble.stopListening()
        _state.update { it.copy(receivingUntil = null) }
        stopAfterTransfer = true
    }

    private fun stopReceiving() {
        offTimer?.cancel()
        offTimer = null
        stopAfterTransfer = false
        _state.update { it.copy(receivingUntil = null) }
        net.withdraw()
        ble.stopListening()
        share.stopReceiving()
    }

    /** `id` comes from a notification, which may be about an earlier request. */
    fun answer(accept: Boolean, id: ULong? = now.request?.id) {
        Notifications.cancelShareRequest(ctx)
        val t = now.request?.takeIf { it.id == id } ?: return
        if (!accept) endedHere = true
        share.answer(t.id, accept)
    }

    // ---- Sending ----

    /** Chosen on the Quick Share screen: added to the ones already there. */
    fun pick(uris: List<Uri>) = add(uris, replace = false, missing = "A file couldn't be read.")

    /** "Paste": copied files and pictures are addresses to read them from, anything else is text. */
    fun paste(clip: ClipData?) {
        val items = (0 until (clip?.itemCount ?: 0)).map { clip!!.getItemAt(it) }
        val files = fromOthers(items.mapNotNull { it.uri })
        if (files.isEmpty()) return pickText(items.mapNotNull { it.text ?: it.uri?.toString() }.joinToString("\n"))
        if (now.busy) return problem("Another transfer is running.")
        dismissTransfer()
        pick(files)
    }

    /** Only what another app may hand out, never this app's own files. */
    private fun fromOthers(uris: List<Uri>) =
        uris.filter { it.scheme == "content" && it.authority?.startsWith(ctx.packageName) == false }

    /** A copied text or link, from the clipboard or another app's share menu. Takes the place of files. */
    fun pickText(text: String) {
        if (now.busy) return problem("Another transfer is running.")
        if (text.isBlank()) return problem("There is nothing copied that can be sent. Copy some text, a picture or a file first.")
        if (tooLong(text)) return
        dismissTransfer()
        setPicked(emptyList(), text)
    }

    fun editText(text: String) {
        if (!now.busy && now.pickedText != null && !tooLong(text)) _state.update { it.copy(pickedText = text) }
    }

    private fun tooLong(text: String) = (text.toByteArray().size > quickShareMaxText().toInt()).also {
        if (it) problem("The text is too long. Send it as a file instead.")
    }

    /** From another app's share menu. */
    fun receiveShared(uris: List<Uri>) {
        val safe = fromOthers(uris)
        if (now.busy) return problem("Another transfer is running.")
        dismissTransfer()
        if (safe.isEmpty()) problem("A file couldn't be read.") else add(safe, replace = true, missing = "A file couldn't be read.")
    }

    /** "Resend" or "Retry" in Recent: back to choosing a device, with the same files. */
    fun resend(r: ShareRecord) {
        if (now.busy) return problem("Another transfer is running.")
        if (r.text != null) return pickText(r.text)
        dismissTransfer()
        add(r.sources.map(Uri::parse), replace = true, missing = if (r.sources.size == 1) "The file isn't there any more." else "Some of the files aren't there any more.")
    }

    private fun add(uris: List<Uri>, replace: Boolean, missing: String) {
        if (uris.isEmpty()) return
        scope.launch {
            val had = if (replace) emptyList() else now.picked
            val fresh = uris.distinct().filter { u -> had.none { it.uri == u } }
            val found = withContext(Dispatchers.IO) {
                fresh.map {
                    QuickShareFiles.remember(ctx, it)
                    QuickShareFiles.describe(ctx, it)
                }
            }
            if (null in found) problem(missing)
            val (fits, large) = found.filterNotNull().partition { it.size <= QuickShareFiles.MAX_BYTES }
            large.firstOrNull()?.let { problem("${it.name} is too large. Files can be up to 4 GB each.") }
            if (!now.busy && (fits.isNotEmpty() || now.pickedText == null)) setPicked(had + fits)
        }
    }

    /** Back to the start, with nothing to send. */
    fun clearPicked() {
        if (!now.busy) setPicked(emptyList())
    }

    fun unpick(file: PickedFile) = setPicked(now.picked - file)

    /** With something to send, this looks for devices and shows a code; without, it does neither. */
    private fun setPicked(files: List<PickedFile>, text: String? = null) {
        _state.update { it.copy(picked = files, pickedText = text) }
        if (!now.ready) {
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
        if (appVisible && now.ready) {
            net.search()
            ble.search()
        } else if (net.searching) {
            net.stopSearch()
            ble.stopSearch()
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
                ble.forget()
                servicesChanged(announced)
            }
            .onFailure { problem(words(it)) }
    }

    private fun servicesChanged(all: List<QuickShareNet.Service>) {
        announced = all
        devicesChanged()
    }

    /** On the Wi-Fi, by Bluetooth, or both: the same device has the same id. */
    private fun devicesChanged() {
        if (!now.ready) return
        val seen = announced.mapNotNull { s -> share.nearby(s.name, s.txt)?.let { it to s } }
        services = seen.associate { (d, s) -> d.id to s }
        val all = (ble.found.map { it.device } + seen.map { it.first }).associateBy { it.id }.values
        _state.update { it.copy(devices = all.sortedBy { d -> d.name.lowercase() }) }
        // Scanning the code is the choice of device.
        val d = now.devices.firstOrNull { it.scanned } ?: return
        if (now.busy) return
        val wait = if (d.id in services) 0 else ble.found.firstOrNull { it.device.id == d.id }?.let { it.since + WIFI_FIRST_MS - SystemClock.elapsedRealtime() } ?: 0
        if (wait <= 0) send(d) else main.postDelayed(again, wait)
    }

    private val again = Runnable { devicesChanged() }

    fun send(device: QuickShareDevice) {
        val to = services[device.id]?.to.orEmpty()
        val near = ble.found.firstOrNull { it.device.id == device.id }
        if (to.isEmpty() && near == null) return
        val files = now.picked
        val text = now.pickedText
        if (if (text != null) text.isBlank() else files.isEmpty()) return
        if (now.busy) return
        val link = near?.let { QuickShareLink(ctx, it.bluetooth, it.psm) }
        _state.update { it.copy(starting = true) }
        scope.launch {
            // Online files may have to be fetched first.
            val open = if (text != null) emptyList() else withContext(Dispatchers.IO) { QuickShareFiles.open(ctx, files) }
            if (text != null) {
                runCatching { share.sendText(now.name, to, link, text, device.scanned) }
                    .onSuccess { id ->
                        val about = quickShareDescribe(text)
                        val t = ShareTransfer(
                            id, true, device.name, device.id, kind = device.kind, files = emptyList(), text = about, content = text,
                            total = about.size.toLong(), step = ShareStep.CONNECTING, slowWifi = QuickShareFiles.slowWifi(ctx),
                        )
                        _state.update { it.copy(transfer = t) }
                    }
                    .onFailure { problem(words(it)) }
            } else if (open == null) {
                problem("A file couldn't be read.")
            } else {
                runCatching { share.sendOpenFiles(now.name, to, link, open, device.scanned) }
                    .onSuccess { id ->
                        val list = open.map { QuickShareFile(it.name, it.size) }
                        val t = ShareTransfer(
                            id, true, device.name, device.id, files, device.kind, list, total = list.sumOf { it.size.toLong() },
                            step = ShareStep.CONNECTING, slowWifi = QuickShareFiles.slowWifi(ctx),
                        )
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
        val t = now.transfer?.takeIf { it.active } ?: return
        endedHere = true
        share.cancel(t.id)
    }

    /** After a failure: to the same device if it's still there, otherwise back to choosing one. */
    fun retry() {
        val t = now.transfer?.takeIf { it.sending && !now.busy } ?: return
        dismissTransfer()
        now.devices.firstOrNull { it.id == t.deviceId }?.let(::send)
    }

    /** After a success: the same again, for another device. */
    fun sendToAnother() {
        val t = now.transfer?.takeIf { it.sending && !now.busy } ?: return
        dismissTransfer()
        setPicked(t.sources, t.content)
    }

    fun dismissTransfer() {
        if (now.busy) return
        prefs.edit { remove(KEY_UNREAD) }
        _state.update { it.copy(transfer = null) }
    }

    /** "Show" in Recent: a received text once more. */
    fun showText(r: ShareRecord) {
        if (now.busy) return problem("Another transfer is running.")
        _state.update { it.copy(transfer = received(r.device, r.text ?: return)) }
    }

    private fun received(device: String, text: String): ShareTransfer {
        val about = quickShareDescribe(text)
        return ShareTransfer(
            0u, false, device, kind = QuickShareKind.UNKNOWN, files = emptyList(), text = about, content = text,
            total = about.size.toLong(), step = ShareStep.DONE,
        )
    }

    private fun loadUnread(): ShareTransfer? = runCatching {
        JSONObject(prefs.getString(KEY_UNREAD, null) ?: return null).let { received(it.getString("device"), it.getString("text")) }
    }.getOrNull()

    // ---- Events ----

    private fun handle(id: ULong, e: QuickShareEvent) {
        if (now.starting) {
            early += id to e
            return
        }
        if (e is QuickShareEvent.Request) {
            val t = ShareTransfer(
                id, false, e.device, kind = e.kind, files = e.files, text = e.text, total = e.total.toLong(), step = ShareStep.ASKING, code = e.code,
                slowWifi = QuickShareFiles.slowWifi(ctx),
            )
            endedHere = false
            _state.update { it.copy(transfer = t) }
            if (!appVisible) notifyRequest(t)
            keepRunning()
            return
        }
        val t = now.transfer?.takeIf { it.id == id } ?: return
        val next = when (e) {
            is QuickShareEvent.Request -> return
            is QuickShareEvent.Code -> t.copy(code = e.code, step = ShareStep.ASKING)
            is QuickShareEvent.Accepted -> t.copy(step = ShareStep.MOVING)
            is QuickShareEvent.Progress -> t.copy(doneBytes = e.done.toLong(), bytesPerSec = e.bytesPerSec.toLong())
            is QuickShareEvent.FileSaved -> t.copy(saved = t.saved + SavedFile(e.name, e.place))
            is QuickShareEvent.Text -> t.copy(content = e.text)
            is QuickShareEvent.Finished -> t.copy(step = ShareStep.DONE)
            is QuickShareEvent.Failed -> t.copy(
                step = ShareStep.FAILED, network = e.network,
                why = if (e.network && QuickShareWifi.blocked) "Wi-Fi Direct is in use. Leave the Wi-Fi Direct group first, then try again." else e.why,
            )
        }
        _state.update { it.copy(transfer = next) }
        if (e is QuickShareEvent.FileSaved && QuickShareFiles.savesByPath) {
            QuickShareFiles.addToLibrary(ctx, e.place) { address -> main.post { moved(e.place, address) } }
        }
        if (!next.active) ended(next)
    }

    /** A saved file has a new address. */
    private fun moved(from: String, to: String) {
        _state.update { s ->
            s.copy(
                transfer = s.transfer?.let { t -> t.copy(saved = t.saved.map { if (it.place == from) it.copy(place = to) else it }) },
                history = s.history.map { r -> r.copy(saved = r.saved.map { if (it == from) to else it }) },
            )
        }
        saveHistory()
    }

    private fun ended(t: ShareTransfer) {
        val record = ShareRecord(
            System.currentTimeMillis(), t.sending, t.device, if (t.text != null) listOf(summary(t)) else t.files.map { it.name }, t.total,
            t.why.takeIf { t.step == ShareStep.FAILED }, t.saved.map { it.place }, t.sources.map { it.uri.toString() }, t.content,
        )
        if (!t.sending && t.content != null && t.step == ShareStep.DONE) {
            prefs.edit { putString(KEY_UNREAD, JSONObject().put("device", t.device).put("text", t.content).toString()) }
        }
        _state.update { it.copy(history = (listOf(record) + it.history).take(MAX_HISTORY)) }
        saveHistory()
        Notifications.cancelShareRequest(ctx)
        if (endedHere && t.step == ShareStep.FAILED) {
            _state.update { it.copy(transfer = null) }
        } else if (!appVisible) {
            val names = summary(t)
            when {
                t.step == ShareStep.FAILED -> Notifications.showShareResult(ctx, "Quick Share stopped", t.why)
                t.sending -> Notifications.showShareResult(ctx, "Sent to ${t.device}", names)
                t.content != null -> Notifications.showShareResult(
                    ctx, "${if (quickShareDescribe(t.content).link) "Link" else "Text"} from ${t.device}", "Tap to see it.",
                )
                else -> Notifications.showShareResult(ctx, "Saved to Downloads", names)
            }
        }
        endedHere = false
        if (t.sending && t.step == ShareStep.DONE) setPicked(emptyList())
        if (stopAfterTransfer) stopReceiving()
    }

    private fun notifyRequest(t: ShareTransfer) =
        Notifications.showShareRequest(ctx, t.id, "${t.device} wants to send you ${whatIsSent(t)}", t.code.orEmpty())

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
                    .put("bytes", r.bytes).put("saved", JSONArray(r.saved)).put("sources", JSONArray(r.sources)).apply { r.problem?.let { put("problem", it) } },
            )
        }
        prefs.edit { putString(KEY_HISTORY, list.toString()) }
        val needed = now.history.flatMap { it.sources } + now.picked.map { it.uri.toString() }
        scope.launch(Dispatchers.IO) { QuickShareFiles.forgetExcept(ctx, needed.toSet()) }
    }

    private fun loadHistory(): List<ShareRecord> = runCatching {
        val list = JSONArray(prefs.getString(KEY_HISTORY, "[]"))
        fun strings(a: JSONArray) = List(a.length()) { a.getString(it) }
        List(list.length()) { i ->
            val o = list.getJSONObject(i)
            ShareRecord(
                o.getLong("date"), o.getBoolean("sent"), o.getString("device"), strings(o.getJSONArray("files")),
                o.getLong("bytes"), if (o.has("problem")) o.getString("problem") else null, strings(o.getJSONArray("saved")),
                o.optJSONArray("sources")?.let(::strings).orEmpty(),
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
