package my.rfhn.app.terralink.quickshare

import android.app.DownloadManager
import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.media.MediaScannerConnection
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Environment
import android.os.ParcelFileDescriptor
import android.os.StatFs
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.util.Log
import android.util.Size
import android.webkit.MimeTypeMap
import androidx.annotation.RequiresApi
import uniffi.terralink_core.QuickShareOpenFile
import uniffi.terralink_core.QuickShareSlot
import uniffi.terralink_core.QuickShareStorage

/** A file to send. It stays where it is and is read from there. */
data class PickedFile(val uri: Uri, val name: String, val size: Long)

/**
 * Saves to the phone's Downloads folder (Android 10+). Until a file is complete, other apps don't
 * see it. Called from Quick Share's threads, and must not throw: an exception would end the app.
 */
@RequiresApi(29)
class DownloadsStorage(context: Context) : QuickShareStorage {
    private val resolver = context.applicationContext.contentResolver

    override fun freeSpace(): ULong? = quiet { StatFs(Environment.getExternalStorageDirectory().path).availableBytes.toULong() }

    override fun create(name: String): QuickShareSlot? = quiet {
        val values = ContentValues().apply {
            put(MediaStore.Downloads.DISPLAY_NAME, name)
            put(MediaStore.Downloads.MIME_TYPE, QuickShareFiles.mimeOf(name))
            put(MediaStore.Downloads.IS_PENDING, 1)
        }
        val uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values) ?: return@quiet null
        val file = quiet { resolver.openFileDescriptor(uri, "w") }
        if (file == null) {
            discard(uri.toString())
            null
        } else {
            QuickShareSlot(uri.toString(), file.detachFd())
        }
    }

    override fun finish(place: String): Boolean = quiet {
        val done = ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }
        resolver.update(Uri.parse(place), done, null, null) > 0
    } ?: false

    override fun discard(place: String) {
        quiet { resolver.delete(Uri.parse(place), null, null) }
    }

    private fun <T> quiet(run: () -> T?): T? = runCatching(run).onFailure { Log.w("QuickShare", "saving failed", it) }.getOrNull()
}

object QuickShareFiles {
    const val MAX_BYTES = 4L shl 30
    private const val GOOGLE = "com.google.android.gms"

    fun mimeOf(name: String): String =
        MimeTypeMap.getSingleton().getMimeTypeFromExtension(name.substringAfterLast('.', "").lowercase()) ?: "application/octet-stream"

    /** Keeps access to a picked file, so that it can be sent again later. Not every app allows it. */
    fun remember(ctx: Context, uri: Uri) {
        runCatching { ctx.contentResolver.takePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION) }
    }

    /** Gives back access that Recent doesn't need any more: Android only keeps so many. */
    fun forgetExcept(ctx: Context, needed: Set<String>) {
        runCatching {
            ctx.contentResolver.persistedUriPermissions.filter { it.uri.toString() !in needed }.forEach {
                ctx.contentResolver.releasePersistableUriPermission(it.uri, Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
        }
    }

    /** A small picture of it, or null when there is none. */
    fun thumbnail(ctx: Context, uri: Uri): Bitmap? =
        if (Build.VERSION.SDK_INT < 29) null else runCatching { ctx.contentResolver.loadThumbnail(uri, Size(160, 160), null) }.getOrNull()

    /** On 2.4 GHz Wi-Fi, which makes big files slow. */
    @Suppress("DEPRECATION") // Its replacement answers later and needs more permissions.
    fun slowWifi(ctx: Context): Boolean = runCatching {
        (ctx.applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager).connectionInfo.frequency in 2400..2500
    }.getOrDefault(false)

    /** Null for something that can't be read as a file. */
    fun describe(ctx: Context, uri: Uri): PickedFile? = runCatching {
        ctx.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use { c ->
            if (!c.moveToFirst()) return null
            // Some apps don't say how large a copied picture is.
            val size = if (c.isNull(1)) ctx.contentResolver.openFileDescriptor(uri, "r")?.use { it.statSize } ?: -1 else c.getLong(1)
            if (size < 0) return null
            PickedFile(uri, c.getString(0) ?: "file", size)
        }
    }.getOrNull()

    /** All of them, or null with none left open. */
    fun open(ctx: Context, files: List<PickedFile>): List<QuickShareOpenFile>? {
        val open = mutableListOf<Pair<PickedFile, ParcelFileDescriptor>>()
        for (f in files) {
            val fd = runCatching { ctx.contentResolver.openFileDescriptor(f.uri, "r") }.getOrNull()
            if (fd == null) {
                open.forEach { runCatching { it.second.close() } }
                return null
            }
            open += f to fd
        }
        return open.map { (f, fd) ->
            // The size now: it may have changed since it was picked. Unknown for some online files.
            val size = fd.statSize.takeIf { it >= 0 } ?: f.size
            QuickShareOpenFile(f.name, size.toULong(), fd.detachFd())
        }
    }

    /** Android 9 and older save by path. Opening needs an address, which the media library gives. */
    fun addToLibrary(ctx: Context, path: String, onAddress: (String) -> Unit) {
        MediaScannerConnection.scanFile(ctx, arrayOf(path), arrayOf(mimeOf(path))) { _, uri -> uri?.let { onAddress(it.toString()) } }
    }

    @Suppress("DEPRECATION") // Only for Android 9 and older.
    fun oldDownloads(): String = Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS).apply { mkdirs() }.path

    fun exists(ctx: Context, place: String): Boolean =
        runCatching { ctx.contentResolver.openFileDescriptor(Uri.parse(place), "r")?.use { true } }.getOrNull() ?: false

    /** False when no app opens this kind of file. */
    fun view(ctx: Context, place: String, name: String): Boolean = start(
        ctx,
        Intent(Intent.ACTION_VIEW).setDataAndType(Uri.parse(place), mimeOf(name)).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION),
    )

    fun showDownloads(ctx: Context): Boolean = start(ctx, Intent(DownloadManager.ACTION_VIEW_DOWNLOADS))

    // ---- The phone's own Quick Share, as a backup ----

    private fun receiveIntent() = Intent("$GOOGLE.RECEIVE_NEARBY").setPackage(GOOGLE).setType("*/*")

    fun builtInCanReceive(ctx: Context): Boolean = receiveIntent().resolveActivity(ctx.packageManager) != null

    fun receiveBuiltIn(ctx: Context): Boolean = start(ctx, receiveIntent())

    /** Android's share menu with these files; Quick Share is in it. */
    fun sendBuiltIn(ctx: Context, files: List<PickedFile>): Boolean {
        val uris = ArrayList(files.map { it.uri })
        val send = if (uris.size == 1) {
            Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_STREAM, uris[0]).setType(mimeOf(files[0].name))
        } else {
            Intent(Intent.ACTION_SEND_MULTIPLE).putParcelableArrayListExtra(Intent.EXTRA_STREAM, uris).setType("*/*")
        }
        // Lets the chosen app read them.
        send.clipData = ClipData.newRawUri(null, uris[0]).apply { uris.drop(1).forEach { addItem(ClipData.Item(it)) } }
        send.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        return start(ctx, Intent.createChooser(send, null))
    }

    /** The same for a text. */
    fun sendBuiltIn(ctx: Context, text: String): Boolean =
        start(ctx, Intent.createChooser(Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_TEXT, text).setType("text/plain"), null))

    private fun start(ctx: Context, intent: Intent): Boolean = try {
        ctx.startActivity(intent)
        true
    } catch (_: ActivityNotFoundException) {
        false
    } catch (_: SecurityException) {
        false
    }

    val savesByPath = Build.VERSION.SDK_INT < 29
}
