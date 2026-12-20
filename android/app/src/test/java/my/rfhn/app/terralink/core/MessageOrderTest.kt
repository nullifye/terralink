package my.rfhn.app.terralink.core

import org.junit.Assert.assertEquals
import org.junit.Test
import uniffi.terralink_core.ChatMessage
import uniffi.terralink_core.DeliveryStatus

class MessageOrderTest {
    private fun msg(id: String, at: Int, mine: Boolean = false) = ChatMessage(
        messageId = id, senderId = "a", senderName = "A", recipientId = null, text = id, timestampEpoch = at.toULong(),
        hops = 1u, isOutgoing = mine, status = DeliveryStatus.DELIVERED, call = null, isRequest = false, groupId = null, voice = null, receipts = null,
    )

    private val shown = listOf(msg("x", 1000), msg("y", 2000), msg("z", 3000))
    private fun order(m: ChatMessage, hasEarlier: Boolean = false) = withArrived(shown, m, hasEarlier).joinToString("") { it.messageId }

    @Test
    fun lateMessagesGoWhereTheyBelong() {
        assertEquals("xy1z", order(msg("1", 2500)))
        assertEquals("1xyz", order(msg("1", 500)))
        assertEquals("xyz", order(msg("1", 500), hasEarlier = true))
        assertEquals(listOf("1"), withArrived(emptyList(), msg("1", 5), true).map { it.messageId })
    }

    @Test
    fun othersGoAtTheEnd() {
        assertEquals("xyz1", order(msg("1", 3100)))
        assertEquals("clocks differ a little", "xyz1", order(msg("1", 2900)))
        assertEquals("one's own, whatever the others' clocks say", "xyz1", order(msg("1", 1500, mine = true)))
    }
}
