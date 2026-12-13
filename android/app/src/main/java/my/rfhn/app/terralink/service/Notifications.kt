package my.rfhn.app.terralink.service

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.graphics.Color
import android.media.AudioAttributes
import android.media.RingtoneManager
import androidx.core.app.NotificationCompat
import androidx.core.app.Person
import my.rfhn.app.terralink.R
import my.rfhn.app.terralink.ui.MainActivity
import uniffi.terralink_core.CallMode
import uniffi.terralink_core.ChatMessage

object Notifications {
    const val CH_RADIO = "radio"
    // Channel sound/vibration can't change after creation, hence the versioned ids.
    const val CH_CALLS = "calls_v2"
    const val CH_MESSAGES = "messages_v2"
    const val CH_EMERGENCY = "emergency_v2"
    private val LEGACY_CHANNELS = listOf("calls", "messages", "emergency")
    private val VIBRATE_MESSAGE = longArrayOf(0, 250, 150, 250)
    private val VIBRATE_EMERGENCY = longArrayOf(0, 700, 250, 700, 250, 700)
    val VIBRATE_RING = longArrayOf(0, 1000, 1000)
    const val ID_RADIO = 1
    const val ID_INCOMING_CALL = 2
    const val EXTRA_ACCEPT_CALL = "accept_call"
    const val EXTRA_CHANNEL = "channel"

    fun createChannels(ctx: Context) {
        val nm = ctx.getSystemService(NotificationManager::class.java)
        LEGACY_CHANNELS.forEach { nm.deleteNotificationChannel(it) }
        val alert = AudioAttributes.Builder()
            .setUsage(AudioAttributes.USAGE_NOTIFICATION)
            .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
            .build()
        val ring = AudioAttributes.Builder()
            .setUsage(AudioAttributes.USAGE_NOTIFICATION_RINGTONE)
            .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
            .build()
        nm.createNotificationChannels(
            listOf(
                NotificationChannel(CH_RADIO, "Radio status", NotificationManager.IMPORTANCE_LOW).apply {
                    setShowBadge(false)
                },
                NotificationChannel(CH_CALLS, "Incoming calls", NotificationManager.IMPORTANCE_HIGH).apply {
                    description = "Rings until you answer or decline"
                    setSound(RingtoneManager.getDefaultUri(RingtoneManager.TYPE_RINGTONE), ring)
                    enableVibration(true)
                    vibrationPattern = VIBRATE_RING
                    lockscreenVisibility = Notification.VISIBILITY_PUBLIC
                },
                NotificationChannel(CH_MESSAGES, "Direct messages", NotificationManager.IMPORTANCE_HIGH).apply {
                    description = "Pop-up with sound for new direct messages"
                    setSound(RingtoneManager.getDefaultUri(RingtoneManager.TYPE_NOTIFICATION), alert)
                    enableVibration(true)
                    vibrationPattern = VIBRATE_MESSAGE
                    enableLights(true)
                },
                NotificationChannel(CH_EMERGENCY, "Emergency broadcasts", NotificationManager.IMPORTANCE_HIGH).apply {
                    description = "Loud alert with long vibration for the Community Emergency Channel"
                    setSound(RingtoneManager.getDefaultUri(RingtoneManager.TYPE_NOTIFICATION), alert)
                    enableVibration(true)
                    vibrationPattern = VIBRATE_EMERGENCY
                    enableLights(true)
                    lightColor = Color.RED
                    lockscreenVisibility = Notification.VISIBILITY_PUBLIC
                },
            ),
        )
    }

    private fun openApp(ctx: Context, request: Int, extras: Intent.() -> Unit = {}): PendingIntent =
        PendingIntent.getActivity(
            ctx,
            request,
            Intent(ctx, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP).apply(extras),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

    fun radio(ctx: Context, text: String): Notification =
        NotificationCompat.Builder(ctx, CH_RADIO)
            .setSmallIcon(R.drawable.ic_stat_radio)
            .setContentTitle("TerraLink radio active")
            .setContentText(text)
            .setOngoing(true)
            .setContentIntent(openApp(ctx, 0))
            .addAction(0, "Stop", PendingIntent.getService(
                ctx, 1, Intent(ctx, TerraLinkService::class.java).setAction(TerraLinkService.ACTION_STOP),
                PendingIntent.FLAG_IMMUTABLE,
            ))
            .build()

    fun showIncomingCall(ctx: Context, peerName: String, mode: CallMode) {
        val full = openApp(ctx, 10)
        val answer = openApp(ctx, 11) { putExtra(EXTRA_ACCEPT_CALL, true) }
        val decline = PendingIntent.getService(
            ctx, 12, Intent(ctx, TerraLinkService::class.java).setAction(TerraLinkService.ACTION_DECLINE),
            PendingIntent.FLAG_IMMUTABLE,
        )
        val text = if (mode == CallMode.PUSH_TO_TALK) "Incoming walkie-talkie call" else "Incoming voice call"
        fun base() = NotificationCompat.Builder(ctx, CH_CALLS)
            .setSmallIcon(R.drawable.ic_stat_radio)
            .setContentTitle(peerName)
            .setContentText(text)
            .setCategory(NotificationCompat.CATEGORY_CALL)
            .setPriority(NotificationCompat.PRIORITY_MAX)
            .setOngoing(true)
            .setFullScreenIntent(full, true)
            .setContentIntent(full)
            .setVibrate(VIBRATE_RING)
        val caller = Person.Builder().setName(peerName).setImportant(true).build()
        // CallStyle gives the system's solid red Decline / green Answer buttons (Android 12+ native,
        // emulated by AndroidX on older versions); plain actions are the fallback if it is refused.
        val n = try {
            base()
                .setStyle(NotificationCompat.CallStyle.forIncomingCall(caller, decline, answer))
                .addPerson(caller)
                .build()
        } catch (e: IllegalArgumentException) {
            base().addAction(0, "Decline", decline).addAction(0, "Answer", answer).build()
        }
        n.flags = n.flags or Notification.FLAG_INSISTENT // repeat the ringtone until answered/declined
        post(ctx, ID_INCOMING_CALL, n)
    }

    fun cancelIncomingCall(ctx: Context) {
        ctx.getSystemService(NotificationManager::class.java).cancel(ID_INCOMING_CALL)
    }

    fun showMessage(ctx: Context, channelKey: String, m: ChatMessage) {
        val emergency = m.recipientId == null
        val missed = m.call != null
        val text = if (missed) "Missed ${if (m.call?.mode == CallMode.PUSH_TO_TALK) "walkie-talkie" else "voice"} call" else m.text
        // The location line shows as "📍 Location" in the one-line view; the expanded view keeps the coordinates.
        val line = if (missed) text else uniffi.terralink_core.locationPreview(text)
        val n = NotificationCompat.Builder(ctx, if (emergency) CH_EMERGENCY else CH_MESSAGES)
            .setSmallIcon(R.drawable.ic_stat_radio)
            .setContentTitle(if (emergency) "Emergency · ${m.senderName}" else m.senderName)
            .setContentText(line)
            .setStyle(NotificationCompat.BigTextStyle().bigText(text))
            .setCategory(if (missed) NotificationCompat.CATEGORY_MISSED_CALL else NotificationCompat.CATEGORY_MESSAGE)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setVibrate(if (emergency) VIBRATE_EMERGENCY else VIBRATE_MESSAGE)
            .setDefaults(NotificationCompat.DEFAULT_SOUND)
            .setAutoCancel(true)
            .setContentIntent(openApp(ctx, channelKey.hashCode()) { putExtra(EXTRA_CHANNEL, channelKey) })
            .build()
        post(ctx, 1000 + (channelKey.hashCode() and 0xffff), n)
    }

    fun cancelMessages(ctx: Context, channelKey: String) {
        ctx.getSystemService(NotificationManager::class.java).cancel(1000 + (channelKey.hashCode() and 0xffff))
    }

    private fun post(ctx: Context, id: Int, n: Notification) {
        try {
            ctx.getSystemService(NotificationManager::class.java).notify(id, n)
        } catch (_: SecurityException) {
        }
    }
}
