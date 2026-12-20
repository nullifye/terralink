package my.rfhn.app.terralink.ui

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import my.rfhn.app.terralink.core.NodeRepository
import uniffi.terralink_core.ChatMessage
import uniffi.terralink_core.MemberReceipt
import uniffi.terralink_core.MessageInfo
import java.text.DateFormat
import java.util.Date

private val infoTimeFmt: DateFormat = DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.MEDIUM)

private fun infoTime(epochSecs: ULong): String = infoTimeFmt.format(Date(epochSecs.toLong() * 1000))

/** The rows that have a value, in order: label to value (an empty value is a label-only row). */
private fun infoRows(i: MessageInfo): List<Pair<String, String>> = buildList {
    add("Sent" to infoTime(i.sentAt))
    i.receivedAt?.let { add("Received" to infoTime(it)) }
    i.deliveredAt?.let { add("Delivered" to infoTime(it)) }
    i.readAt?.let { add("Read" to infoTime(it)) }
    val hops = i.hops.toInt()
    if (hops > 0) add("Hops" to if (hops == 1 && !i.isOutgoing) "Direct" else if (hops == 1) "1 hop" else "$hops hops")
    i.arrival?.ifBlank { null }?.let { add("Arrived" to it) }
    i.signal?.ifBlank { null }?.let { add("Signal" to it) }
    if (i.isOutgoing && i.attempts > 0u) add("Attempts" to "${i.attempts}")
    if (i.fromMailbox) add("Kept and handed over by another device" to "")
    val holders = i.mailboxHolders.toInt()
    if (holders > 0) add((if (holders == 1) "Kept in 1 mailbox" else "Kept in $holders mailboxes") to "")
}

private val memberTimeFmt: DateFormat = DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT)

/** What a member did with an own group message, and when. */
private fun memberState(r: MemberReceipt): String {
    val time = (r.readAt ?: r.deliveredAt)?.let { memberTimeFmt.format(Date(it.toLong() * 1000)) }
    return when {
        r.readAt != null -> "Read $time"
        r.deliveredAt != null -> "Delivered $time"
        r.needsUpdate -> "Needs TerraLink 1.3.0"
        else -> "Not confirmed yet"
    }
}

/** "Info" from a message's menu: when it was sent, received, delivered and read, and how it travelled. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun MessageInfoSheet(m: ChatMessage, onDismiss: () -> Unit) {
    var info by remember { mutableStateOf<MessageInfo?>(null) }
    var loaded by remember { mutableStateOf(false) }
    // Reload when the message's status changes while the sheet is open.
    LaunchedEffect(m.messageId, m.status, m.receipts) {
        info = withContext(Dispatchers.IO) { NodeRepository.messageInfo(m.messageId) }
        loaded = true
    }
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = tl.bg,
    ) {
        Column(Modifier.verticalScroll(rememberScrollState()).navigationBarsPadding().padding(bottom = 24.dp)) {
            Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
                Text("Message Info", color = tl.text, fontSize = 17.sp, fontWeight = FontWeight.SemiBold)
                if (m.isOutgoing) {
                    Text(m.receipts?.let(::groupStatusLabel) ?: statusLabel(m.status), color = tl.secondary, fontSize = 13.sp, modifier = Modifier.padding(top = 2.dp))
                }
            }
            Spacer(Modifier.height(16.dp))
            val i = info
            GroupCard {
                if (i == null) {
                    Text(
                        if (loaded) "No details for this message" else "Loading…",
                        color = tl.secondary, fontSize = 15.sp, modifier = Modifier.padding(16.dp),
                    )
                } else {
                    infoRows(i).forEachIndexed { n, (label, value) ->
                        if (n > 0) RowDivider(16.dp)
                        InfoRow(label, value)
                    }
                }
            }
            if (i != null && i.members.isNotEmpty()) {
                SectionHeader("Members")
                GroupCard {
                    i.members.forEachIndexed { n, r ->
                        if (n > 0) RowDivider(16.dp)
                        InfoRow(r.displayName, memberState(r))
                    }
                }
            }
        }
    }
}
