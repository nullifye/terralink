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
import android.text.format.DateUtils
import android.widget.RemoteViews
import androidx.core.app.NotificationCompat
import androidx.core.app.Person
import my.rfhn.app.terralink.R
import my.rfhn.app.terralink.core.messagePreview
import my.rfhn.app.terralink.ui.MainActivity
import uniffi.terralink_core.AlertKind
import uniffi.terralink_core.CallMode
import uniffi.terralink_core.ChatMessage
import uniffi.terralink_core.LoudAlert

object Notifications {
    const val CH_RADIO = "radio"
    private const val CH_PROBLEMS = "problems"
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
    private const val ID_RADIO_OFF = 3
    const val ID_SHARE = 4
    private const val ID_SHARE_REQUEST = 5
    /** Silent itself: AlertCenter makes the sound, which a channel can't at full volume. */
    private const val CH_ALERTS = "alerts"
    /** With an alarm sound, for when Android keeps the app from making one. */
    private const val CH_ALERTS_SOUND = "alerts_sound"
    private const val CH_SHARE = "share"
    private const val CH_SHARE_REQUEST = "share_request"
    const val EXTRA_SHARE = "quick_share"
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
                NotificationChannel(CH_PROBLEMS, "Radio problems", NotificationManager.IMPORTANCE_DEFAULT).apply {
                    description = "When Android keeps TerraLink from running in the background"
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
                NotificationChannel(CH_ALERTS, "Ring and SOS", NotificationManager.IMPORTANCE_HIGH).apply {
                    description = "When someone you trust rings this phone or needs help"
                    setSound(null, null)
                    enableLights(true)
                    lightColor = Color.RED
                    lockscreenVisibility = Notification.VISIBILITY_PUBLIC
                },
                NotificationChannel(CH_ALERTS_SOUND, "Ring and SOS (backup sound)", NotificationManager.IMPORTANCE_HIGH).apply {
                    description = "Used when Android doesn't let TerraLink sound at full volume itself"
                    setSound(
                        RingtoneManager.getDefaultUri(RingtoneManager.TYPE_ALARM),
                        AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_ALARM)
                            .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION).build(),
                    )
                    lockscreenVisibility = Notification.VISIBILITY_PUBLIC
                },
                NotificationChannel(CH_SHARE, "Quick Share", NotificationManager.IMPORTANCE_LOW).apply {
                    description = "While this phone is visible to nearby devices, or files are on their way"
                    setShowBadge(false)
                },
                NotificationChannel(CH_SHARE_REQUEST, "Quick Share requests", NotificationManager.IMPORTANCE_HIGH).apply {
                    description = "When someone nearby wants to send you files, and when a transfer has ended"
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

    /** Status only: stopping the radio is in Settings, where it can't be tapped by accident. */
    fun radio(ctx: Context, text: String): Notification =
        NotificationCompat.Builder(ctx, CH_RADIO)
            .setSmallIcon(R.drawable.ic_stat_radio)
            .setContentTitle("TerraLink active")
            .setContentText(text)
            .setOngoing(true)
            .setAutoCancel(false)
            .setContentIntent(openApp(ctx, 0))
            .build()

    /** Android refused to start the radio in the background: opening the app starts it. */
    fun showRadioOff(ctx: Context) {
        val n = NotificationCompat.Builder(ctx, CH_PROBLEMS)
            .setSmallIcon(R.drawable.ic_stat_radio)
            .setContentTitle("TerraLink is off")
            .setContentText("Peers can't reach you. Tap to reconnect.")
            .setAutoCancel(true)
            .setContentIntent(openApp(ctx, 0))
            .build()
        post(ctx, ID_RADIO_OFF, n)
    }

    fun cancelRadioOff(ctx: Context) {
        ctx.getSystemService(NotificationManager::class.java).cancel(ID_RADIO_OFF)
    }

    /** `peerName` is the caller, or for a group call "<group> · <host>". */
    fun showIncomingCall(ctx: Context, peerName: String, mode: CallMode, group: Boolean = false) {
        val full = openApp(ctx, 10)
        val answer = openApp(ctx, 11) { putExtra(EXTRA_ACCEPT_CALL, true) }
        val decline = PendingIntent.getService(
            ctx, 12, Intent(ctx, TerraLinkService::class.java).setAction(TerraLinkService.ACTION_DECLINE),
            PendingIntent.FLAG_IMMUTABLE,
        )
        val text = when {
            group && mode == CallMode.PUSH_TO_TALK -> "Incoming group walkie-talkie"
            group -> "Incoming group call"
            mode == CallMode.PUSH_TO_TALK -> "Incoming walkie-talkie call"
            else -> "Incoming voice call"
        }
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

    private fun alertId(a: LoudAlert) = 100_000 + ((a.peerId.hashCode() * 31 + a.id.toInt()) and 0xffff)

    /** Opens the alert over the lock screen. Quiet ones (loud alerts are off) look like a message. */
    fun showAlert(ctx: Context, a: LoudAlert, ownSound: Boolean) {
        val sos = a.kind == AlertKind.SOS
        val open = openApp(ctx, alertId(a))
        val stop = PendingIntent.getService(
            ctx, alertId(a),
            Intent(ctx, TerraLinkService::class.java).setAction(TerraLinkService.ACTION_SILENCE)
                .putExtra(TerraLinkService.EXTRA_PEER, a.peerId).putExtra(TerraLinkService.EXTRA_ALERT, a.id.toInt()),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val title = if (sos) "SOS from ${a.name}" else "${a.name} is ringing this device"
        val text = if (sos) "Tap to see where they are." else "Tap Stop to end the sound."
        // Not a system button: Android 17 picks its colour itself here, unreadable on some phones' dark cards.
        val card = RemoteViews(ctx.packageName, R.layout.alert).apply {
            setInt(R.id.alert_stop, "setBackgroundResource", if (sos) R.drawable.alert_sos else R.drawable.alert_ring)
            setTextViewText(R.id.alert_title, title)
            setTextViewText(R.id.alert_text, text)
            setTextViewText(R.id.alert_stop, if (sos) "Silence" else "Stop")
            setOnClickPendingIntent(R.id.alert_stop, stop)
        }
        val channel = when {
            !a.loud -> if (sos) CH_EMERGENCY else CH_MESSAGES
            ownSound -> CH_ALERTS_SOUND
            else -> CH_ALERTS
        }
        val n = NotificationCompat.Builder(ctx, channel)
            .setSmallIcon(R.drawable.ic_stat_radio)
            .setContentTitle(title)
            .setContentText(if (sos) text else "Open to stop the sound.") // closed, it has no button
            .setStyle(NotificationCompat.DecoratedCustomViewStyle())
            .setCustomHeadsUpContentView(card)
            .setCustomBigContentView(card)
            .setCategory(NotificationCompat.CATEGORY_ALARM)
            .setPriority(NotificationCompat.PRIORITY_MAX)
            .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
            .setAutoCancel(false)
            .setOnlyAlertOnce(true)
            .setContentIntent(open)
            .apply { if (a.loud) setFullScreenIntent(open, true) }
            .build()
        if (ownSound && a.loud) n.flags = n.flags or Notification.FLAG_INSISTENT
        post(ctx, alertId(a), n)
    }

    fun cancelAlert(ctx: Context, a: LoudAlert) {
        ctx.getSystemService(NotificationManager::class.java).cancel(alertId(a))
    }

    /** `groupName` is set for a group message: the group is the title and the sender leads the text. */
    fun showMessage(ctx: Context, channelKey: String, m: ChatMessage, groupName: String? = null) {
        val group = m.groupId != null
        // Group messages have no recipient either; only the rest are emergency broadcasts.
        val emergency = !group && m.recipientId == null
        val missed = m.call != null
        val ptt = m.call?.mode == CallMode.PUSH_TO_TALK
        val text = when {
            m.voice != null -> messagePreview(m)
            !missed -> m.text
            group -> if (ptt) "Missed group walkie-talkie" else "Missed group call"
            else -> "Missed ${if (ptt) "walkie-talkie" else "voice"} call"
        }
        // The location line shows as "📍 Location" in the one-line view; the expanded view keeps the coordinates.
        val line = if (missed || m.voice != null) text else uniffi.terralink_core.locationPreview(text)
        val sender = if (group) "${m.senderName}: " else ""
        val n = NotificationCompat.Builder(ctx, if (emergency) CH_EMERGENCY else CH_MESSAGES)
            .setSmallIcon(R.drawable.ic_stat_radio)
            .setContentTitle(
                when {
                    group -> groupName ?: "Group"
                    // One carried here later says when it was sent.
                    emergency -> "Emergency${lateTime(ctx, m)} · ${m.senderName}"
                    else -> m.senderName
                },
            )
            .setContentText(sender + line)
            .setStyle(NotificationCompat.BigTextStyle().bigText(sender + text))
            .setCategory(if (missed) NotificationCompat.CATEGORY_MISSED_CALL else NotificationCompat.CATEGORY_MESSAGE)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setVibrate(if (emergency) VIBRATE_EMERGENCY else VIBRATE_MESSAGE)
            .setDefaults(NotificationCompat.DEFAULT_SOUND)
            .setAutoCancel(true)
            .setContentIntent(openApp(ctx, channelKey.hashCode()) { putExtra(EXTRA_CHANNEL, channelKey) })
            .build()
        post(ctx, 1000 + (channelKey.hashCode() and 0xffff), n)
    }

    /** " at 14:05" for a message sent more than ten minutes ago. */
    private fun lateTime(ctx: Context, m: ChatMessage): String {
        val sent = m.timestampEpoch.toLong() * 1000
        if (System.currentTimeMillis() - sent < 600_000) return ""
        return " at " + DateUtils.formatDateTime(ctx, sent, DateUtils.FORMAT_SHOW_TIME)
    }

    fun cancelMessages(ctx: Context, channelKey: String) {
        ctx.getSystemService(NotificationManager::class.java).cancel(1000 + (channelKey.hashCode() and 0xffff))
    }

    /** Quick Share's own status, for [QuickShareService]. `percent` is null when there is nothing to measure. */
    fun share(ctx: Context, title: String, text: String, percent: Int?, stop: String): Notification {
        val stopIt = PendingIntent.getService(
            ctx, 21, Intent(ctx, QuickShareService::class.java).setAction(QuickShareService.ACTION_STOP),
            PendingIntent.FLAG_IMMUTABLE,
        )
        return NotificationCompat.Builder(ctx, CH_SHARE)
            .setSmallIcon(R.drawable.ic_stat_radio)
            .setContentTitle(title)
            .setContentText(text)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .setContentIntent(openApp(ctx, 20) { putExtra(EXTRA_SHARE, true) })
            .addAction(0, stop, stopIt)
            .apply { if (percent != null) setProgress(100, percent, false) }
            .build()
    }

    /** With the code, so that it can be compared and answered right here. */
    fun showShareRequest(ctx: Context, id: ULong, title: String, code: String) {
        fun answer(request: Int, action: String) = PendingIntent.getService(
            ctx, request, Intent(ctx, QuickShareService::class.java).setAction(action).putExtra(QuickShareService.EXTRA_ID, id.toLong()),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val text = "Code $code. Accept only if the other device shows the same code."
        val accept = NotificationCompat.Action.Builder(0, "Accept", answer(23, QuickShareService.ACTION_ACCEPT))
            .setAuthenticationRequired(true) // not by someone else, on a locked phone
            .build()
        val n = NotificationCompat.Builder(ctx, CH_SHARE_REQUEST)
            .setSmallIcon(R.drawable.ic_stat_radio)
            .setContentTitle(title)
            .setContentText(text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(text))
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setDefaults(NotificationCompat.DEFAULT_ALL)
            .setAutoCancel(true)
            .setContentIntent(openApp(ctx, 20) { putExtra(EXTRA_SHARE, true) })
            .addAction(0, "Decline", answer(22, QuickShareService.ACTION_DECLINE))
            .addAction(accept)
            .build()
        post(ctx, ID_SHARE_REQUEST, n)
    }

    /** How a transfer ended, while the app wasn't on screen. Takes the request's place. */
    fun showShareResult(ctx: Context, title: String, text: String) {
        val n = NotificationCompat.Builder(ctx, CH_SHARE_REQUEST)
            .setSmallIcon(R.drawable.ic_stat_radio)
            .setContentTitle(title)
            .setContentText(text)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setDefaults(NotificationCompat.DEFAULT_ALL)
            .setAutoCancel(true)
            .setContentIntent(openApp(ctx, 20) { putExtra(EXTRA_SHARE, true) })
            .build()
        post(ctx, ID_SHARE_REQUEST, n)
    }

    fun cancelShareRequest(ctx: Context) {
        ctx.getSystemService(NotificationManager::class.java).cancel(ID_SHARE_REQUEST)
    }

    private fun post(ctx: Context, id: Int, n: Notification) {
        try {
            ctx.getSystemService(NotificationManager::class.java).notify(id, n)
        } catch (_: SecurityException) {
        }
    }
}
