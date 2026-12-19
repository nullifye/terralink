package my.rfhn.app.terralink.core

import uniffi.terralink_core.ChatMessage

/** A message this much older than the last one shown was held up on its way. */
private const val LATE_SECS = 120uL

/**
 * [list] (oldest first) with the new message [m]: at the end, or where it belongs by time when
 * another device brought it late. With [hasEarlier] (older pages not loaded yet), one from before
 * the first shown is left out; it comes with its page.
 */
internal fun withArrived(list: List<ChatMessage>, m: ChatMessage, hasEarlier: Boolean): List<ChatMessage> {
    val last = list.lastOrNull() ?: return listOf(m)
    if (m.isOutgoing || m.timestampEpoch + LATE_SECS >= last.timestampEpoch) return list + m
    val at = list.indexOfLast { it.timestampEpoch <= m.timestampEpoch } + 1
    if (at == 0 && hasEarlier) return list
    return list.subList(0, at) + m + list.subList(at, list.size)
}
