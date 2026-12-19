package my.rfhn.app.terralink.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ExitToApp
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.PersonAdd
import androidx.compose.material.icons.filled.RadioButtonUnchecked
import androidx.compose.material.icons.filled.RemoveCircle
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import my.rfhn.app.terralink.core.Channel
import my.rfhn.app.terralink.core.NodeRepository
import uniffi.terralink_core.ChatMessage
import uniffi.terralink_core.GroupInfo
import uniffi.terralink_core.GroupMember

/** Groups hold up to this many people, the admin included (the core's limit). */
private const val MAX_MEMBERS = 32
private const val NAME_LIMIT = 64

/** The conversation list's single line under a group: its last message (line breaks as spaces), or who is in it. */
fun groupPreview(g: GroupInfo, last: ChatMessage?): String = when {
    last == null -> if (g.left) "You're no longer in this group" else memberCountLabel(g.members.size)
    last.call != null -> last.text
    else -> "${if (last.isOutgoing) "You" else last.senderName}: ${my.rfhn.app.terralink.core.messagePreview(last).replace('\n', ' ')}"
}

fun memberCountLabel(n: Int) = if (n == 1) "1 member" else "$n members"

/** A trusted peer that can join a group. */
private data class Candidate(val peerId: String, val name: String, val reachable: Boolean)

/** Trusted, unblocked peers (the core refuses others), nearby ones first. */
@Composable
private fun trustedCandidates(): List<Candidate> {
    val known by NodeRepository.known.collectAsStateWithLifecycle()
    val peers by NodeRepository.peers.collectAsStateWithLifecycle()
    return known.filter { it.isTrusted && !it.isBlocked }
        .map { k ->
            val live = peers[k.peerId]
            Candidate(k.peerId, live?.displayName ?: k.displayName.ifBlank { NodeRepository.peerName(k.peerId) }, live != null)
        }
        .sortedWith(compareBy<Candidate>({ !it.reachable }, { it.name.lowercase() }))
}

/** iOS sheet title bar: Cancel on the left, the title, and the confirming action on the right. */
@Composable
private fun SheetBar(title: String, action: String, actionEnabled: Boolean, onCancel: () -> Unit, onAction: () -> Unit) {
    Box(Modifier.fillMaxWidth().padding(horizontal = 8.dp)) {
        TextButton(onClick = onCancel, modifier = Modifier.align(Alignment.CenterStart)) {
            Text("Cancel", color = tl.accent, fontSize = 16.sp)
        }
        Text(
            title, color = tl.text, fontSize = 17.sp, fontWeight = FontWeight.SemiBold,
            modifier = Modifier.align(Alignment.Center),
        )
        TextButton(onClick = onAction, enabled = actionEnabled, modifier = Modifier.align(Alignment.CenterEnd)) {
            Text(
                action, fontSize = 16.sp, fontWeight = FontWeight.SemiBold,
                color = if (actionEnabled) tl.accent else tl.secondary.copy(alpha = 0.5f),
            )
        }
    }
}

/**
 * Multi-select list of trusted peers, at most [max] of them. Explains what to do when there
 * is nobody to pick.
 */
@Composable
private fun PeerPicker(
    candidates: List<Candidate>, selected: Set<String>, max: Int, emptyText: String, onChange: (Set<String>) -> Unit,
) {
    GroupCard {
        if (candidates.isEmpty()) {
            Text(emptyText, color = tl.secondary, fontSize = 15.sp, modifier = Modifier.padding(16.dp))
            return@GroupCard
        }
        candidates.forEachIndexed { i, c ->
            if (i > 0) RowDivider(52.dp)
            val on = c.peerId in selected
            val enabled = on || selected.size < max
            Row(
                Modifier.fillMaxWidth()
                    .clickable(enabled = enabled) { onChange(if (on) selected - c.peerId else selected + c.peerId) }
                    .padding(horizontal = 14.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    if (on) Icons.Filled.CheckCircle else Icons.Filled.RadioButtonUnchecked,
                    if (on) "Selected" else null,
                    tint = if (on) tl.accent else tl.secondary.copy(alpha = if (enabled) 0.6f else 0.3f),
                    modifier = Modifier.size(24.dp),
                )
                Spacer(Modifier.width(14.dp))
                Column(Modifier.weight(1f)) {
                    Text(
                        c.name, color = if (enabled) tl.text else tl.secondary, fontSize = 16.sp,
                        maxLines = 1, overflow = TextOverflow.Ellipsis,
                    )
                    ReachableLabel(c.reachable)
                }
            }
        }
    }
}

@Composable
private fun ReachableLabel(reachable: Boolean) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        ReachableDot(reachable)
        Spacer(Modifier.width(5.dp))
        Text(if (reachable) "In range" else "Out of range", color = tl.secondary, fontSize = 12.sp)
    }
}

@Composable
private fun ReachableDot(reachable: Boolean) {
    Box(Modifier.size(8.dp).clip(CircleShape).background(if (reachable) tl.green else tl.secondary.copy(alpha = 0.4f)))
}

/** "New group": a name and the trusted peers to add. `onCreated` gets the new group's id. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NewGroupSheet(onDismiss: () -> Unit, onCreated: (String) -> Unit) {
    var name by rememberSaveable { mutableStateOf("") }
    var selected by remember { mutableStateOf(emptySet<String>()) }
    val candidates = trustedCandidates()
    // Drop anyone who is no longer trusted while the sheet is open.
    val picked = selected.filterTo(mutableSetOf()) { id -> candidates.any { it.peerId == id } }
    val canCreate = name.isNotBlank() && picked.isNotEmpty()
    fun create() {
        if (!canCreate) return
        NodeRepository.createGroup(name, picked.toList())?.let { onCreated(it.groupId) }
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = tl.bg,
    ) {
        SheetBar("New Group", "Create", canCreate, onCancel = onDismiss, onAction = ::create)
        Column(Modifier.verticalScroll(rememberScrollState()).navigationBarsPadding().padding(bottom = 24.dp)) {
            SectionHeader("Name")
            GroupCard {
                BasicTextField(
                    value = name,
                    onValueChange = { name = it.take(NAME_LIMIT) },
                    singleLine = true,
                    textStyle = TextStyle(color = tl.text, fontSize = 16.sp),
                    cursorBrush = SolidColor(tl.accent),
                    keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Words, imeAction = ImeAction.Done),
                    keyboardActions = KeyboardActions(onDone = { create() }),
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 13.dp),
                    decorationBox = { inner ->
                        Box {
                            if (name.isEmpty()) Text("Group name", color = tl.secondary, fontSize = 16.sp)
                            inner()
                        }
                    },
                )
            }
            SectionHeader(if (picked.isEmpty()) "Members" else "Members (${picked.size})")
            PeerPicker(
                candidates, picked, max = MAX_MEMBERS - 1,
                emptyText = "Mark peers as trusted to add them to a group",
            ) { selected = it }
            SectionFooter(
                if (candidates.isEmpty()) "Long-press a peer in Nearby, or open their info in a chat, to trust them."
                else "Only trusted peers can join. Groups hold up to $MAX_MEMBERS people, you included.",
            )
        }
    }
}

/** The admin's "Add members": trusted peers not in the group yet. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun AddMembersSheet(g: GroupInfo, onDismiss: () -> Unit) {
    var selected by remember { mutableStateOf(emptySet<String>()) }
    val trusted = trustedCandidates()
    val candidates = trusted.filter { c -> g.members.none { it.peerId == c.peerId } }
    val anyTrusted = trusted.isNotEmpty()
    val picked = selected.filterTo(mutableSetOf()) { id -> candidates.any { it.peerId == id } }
    val room = (MAX_MEMBERS - g.members.size).coerceAtLeast(0)

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = tl.bg,
    ) {
        SheetBar("Add Members", "Add", picked.isNotEmpty(), onCancel = onDismiss) {
            if (NodeRepository.addGroupMembers(g.groupId, picked.toList()) != null) onDismiss()
        }
        Column(Modifier.verticalScroll(rememberScrollState()).navigationBarsPadding().padding(bottom = 24.dp)) {
            SectionHeader("Trusted peers")
            PeerPicker(
                candidates, picked, max = room,
                emptyText = if (anyTrusted) "Every trusted peer is already in this group"
                else "Mark peers as trusted to add them to a group",
            ) { selected = it }
            SectionFooter(
                if (room == 0) "Groups hold up to $MAX_MEMBERS people"
                else "Room for $room more.",
            )
        }
    }
}

/** Asks before removing a group and its messages from this device (leaving it first if needed). */
@Composable
fun DeleteGroupAlert(g: GroupInfo, onDismiss: () -> Unit, onDeleted: () -> Unit) {
    IosAlert(
        title = "Delete ${g.name.ifBlank { "this group" }}?",
        message = when {
            g.left -> "The group and its messages are removed from this device."
            g.isAdmin -> "You created this group, so this ends it for everyone. Its messages are removed from this device."
            else -> "You'll leave the group, and its messages are removed from this device."
        },
        onDismiss = onDismiss,
        actions = listOf(
            AlertAction("Cancel") { onDismiss() },
            AlertAction("Delete", bold = true, destructive = true) {
                onDismiss()
                NodeRepository.deleteGroup(g.groupId)
                onDeleted()
            },
        ),
    )
}

/**
 * Group info, from the group chat's header: members, and the admin's and everyone's actions.
 * [onDeleted] closes the chat once the group is deleted.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun GroupInfoSheet(groupId: String, onDeleted: () -> Unit, onDismiss: () -> Unit) {
    val groups by NodeRepository.groups.collectAsStateWithLifecycle()
    val g = groups[groupId]
    var adding by remember { mutableStateOf(false) }
    var renaming by remember { mutableStateOf(false) }
    var removing by remember { mutableStateOf<GroupMember?>(null) }
    var leaving by remember { mutableStateOf(false) }
    var deleting by remember { mutableStateOf(false) }
    var deletingChat by remember { mutableStateOf(false) }
    val messages by NodeRepository.messages.collectAsStateWithLifecycle()
    val earlier by NodeRepository.hasEarlier.collectAsStateWithLifecycle()
    val key = Channel.Group(groupId).key

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = tl.bg,
    ) {
        Column(Modifier.verticalScroll(rememberScrollState()).navigationBarsPadding().padding(bottom = 24.dp)) {
            Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
                GroupAvatar(if (g?.left == true) tl.secondary else tl.accent, Modifier.size(72.dp))
                Spacer(Modifier.height(6.dp))
                Text(
                    g?.name?.ifBlank { null } ?: "Group", color = tl.text, fontSize = 22.sp, fontWeight = FontWeight.SemiBold,
                    maxLines = 2, overflow = TextOverflow.Ellipsis, textAlign = TextAlign.Center,
                    modifier = Modifier.padding(horizontal = 24.dp),
                )
                Text(
                    when {
                        g == null -> "This group no longer exists here"
                        g.left -> "You're no longer in this group"
                        else -> memberCountLabel(g.members.size)
                    },
                    color = tl.secondary, fontSize = 14.sp, modifier = Modifier.padding(top = 2.dp),
                )
            }
            if (g == null) return@Column
            // Only the creator changes the group, and only while it lasts.
            val admin = g.isAdmin && !g.left

            if (admin) {
                SectionHeader("Group")
                GroupCard {
                    ListRow(Icons.Filled.Edit, tl.accent, "Rename", onClick = { renaming = true })
                    RowDivider()
                    val full = g.members.size >= MAX_MEMBERS
                    ListRow(
                        Icons.Filled.PersonAdd, if (full) tl.secondary else tl.accent, "Add members",
                        subtitle = if (full) "Groups hold up to $MAX_MEMBERS people" else null,
                        titleColor = if (full) tl.secondary else tl.text,
                        onClick = if (full) null else ({ adding = true }),
                    )
                }
            }

            SectionHeader("Members (${g.members.size})")
            GroupCard {
                g.members.forEachIndexed { i, m ->
                    if (i > 0) RowDivider(40.dp)
                    MemberRow(
                        m, isAdmin = m.peerId == g.adminId,
                        onRemove = if (admin && !m.isMe) ({ removing = m }) else null,
                    )
                }
            }
            if (!g.left) SectionFooter("A green dot means the member is in range now.")

            Spacer(Modifier.height(28.dp))
            val any = !messages[key].isNullOrEmpty() || earlier[key] == true
            GroupCard {
                if (!g.left) {
                    ListRow(
                        Icons.AutoMirrored.Filled.ExitToApp, tl.red, "Leave group", titleColor = tl.red,
                        onClick = { leaving = true },
                    )
                    RowDivider()
                    ListRow(
                        Icons.Filled.Delete, if (any) tl.red else tl.secondary, "Delete chat",
                        titleColor = if (any) tl.red else tl.secondary,
                        onClick = if (any) ({ deletingChat = true }) else null,
                    )
                    RowDivider()
                }
                ListRow(Icons.Filled.Delete, tl.red, "Delete group", titleColor = tl.red, onClick = { deleting = true })
            }
            SectionFooter(
                when {
                    g.left -> "Deleting removes the group and its messages from this device."
                    g.isAdmin -> "You created this group: leaving or deleting it ends it for everyone. Deleting the chat removes only its messages from this device."
                    else -> "Leaving keeps the messages on this device; deleting the group removes them too. Deleting the chat removes only the messages: you stay in the group."
                },
            )
        }
    }

    if (g == null) return
    if (adding) AddMembersSheet(g) { adding = false }
    if (renaming) RenameGroupAlert(g) { renaming = false }
    removing?.let { m ->
        IosAlert(
            title = "Remove ${m.displayName}?",
            message = "They stop receiving this group's messages and calls.",
            onDismiss = { removing = null },
            actions = listOf(
                AlertAction("Cancel") { removing = null },
                AlertAction("Remove", bold = true, destructive = true) {
                    removing = null
                    NodeRepository.removeGroupMember(groupId, m.peerId)
                },
            ),
        )
    }
    if (deletingChat) {
        DeleteChatAlert(
            "Delete this chat?", "The group's messages are removed from this device only. You stay in the group.",
            onDismiss = { deletingChat = false },
        ) { NodeRepository.deleteChat(Channel.Group(groupId)) }
    }
    if (deleting) DeleteGroupAlert(g, onDismiss = { deleting = false }) {
        onDismiss()
        onDeleted()
    }
    if (leaving) {
        IosAlert(
            title = if (g.isAdmin) "End this group?" else "Leave ${g.name}?",
            message = if (g.isAdmin) "You created this group, so leaving ends it for everyone. The chat history stays on each device."
            else "You'll stop receiving its messages and calls. The chat history stays on this device.",
            onDismiss = { leaving = false },
            actions = listOf(
                AlertAction("Cancel") { leaving = false },
                AlertAction("Leave", bold = true, destructive = true) {
                    leaving = false
                    if (NodeRepository.leaveGroup(groupId)) onDismiss()
                },
            ),
        )
    }
}

@Composable
private fun MemberRow(m: GroupMember, isAdmin: Boolean, onRemove: (() -> Unit)?) {
    Row(
        Modifier.fillMaxWidth().padding(start = 16.dp, end = 4.dp, top = 6.dp, bottom = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        ReachableDot(m.isMe || m.isReachable)
        Spacer(Modifier.width(16.dp))
        // The name and its badges take all the room left, so the remove button sits at the same
        // place on every row; a long name shortens before the badges do.
        Row(
            Modifier.weight(1f),
            horizontalArrangement = Arrangement.spacedBy(4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                m.displayName.ifBlank { NodeRepository.peerName(m.peerId) }, color = tl.text, fontSize = 16.sp,
                maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false),
            )
            if (isAdmin) Capsule("Admin", tl.accent, tl.accent.copy(alpha = 0.16f))
            if (m.isMe) Capsule("You", tl.secondary, tl.secondary.copy(alpha = 0.16f))
        }
        if (onRemove != null) {
            IconButton(onClick = onRemove) {
                Icon(Icons.Filled.RemoveCircle, "Remove ${m.displayName}", tint = tl.red, modifier = Modifier.size(22.dp))
            }
        } else {
            // Keeps rows the same height with or without the button.
            Spacer(Modifier.height(48.dp))
        }
    }
}

@Composable
private fun RenameGroupAlert(g: GroupInfo, onDismiss: () -> Unit) {
    var name by remember { mutableStateOf(g.name) }
    val canSave = name.isNotBlank() && name.trim() != g.name
    fun save() {
        if (canSave && NodeRepository.renameGroup(g.groupId, name) != null) onDismiss()
    }
    IosAlert(
        title = "Rename Group",
        message = "Every member sees the new name.",
        onDismiss = onDismiss,
        actions = listOf(
            AlertAction("Cancel", onClick = onDismiss),
            AlertAction("Save", bold = true, enabled = canSave, onClick = ::save),
        ),
    ) {
        IosFieldGroup(
            listOf(
                IosField(
                    name, { name = it.take(NAME_LIMIT) }, "Group name",
                    keyboard = KeyboardOptions(capitalization = KeyboardCapitalization.Words, imeAction = ImeAction.Done),
                    actions = KeyboardActions(onDone = { save() }),
                ),
            ),
        )
    }
}
