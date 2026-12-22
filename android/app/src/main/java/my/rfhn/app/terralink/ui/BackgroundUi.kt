package my.rfhn.app.terralink.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.BatteryAlert
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import my.rfhn.app.terralink.core.BackgroundHealth
import my.rfhn.app.terralink.core.Dates
import my.rfhn.app.terralink.core.OemBrand

/** Home-screen card shown while Android may pause TerraLink in the background. Closing it hides it for a week. */
@Composable
fun BatteryBanner() {
    val unrestricted by BackgroundHealth.unrestricted.collectAsStateWithLifecycle()
    val hidden by BackgroundHealth.bannerHidden.collectAsStateWithLifecycle()
    if (unrestricted || hidden) return
    val ctx = LocalContext.current
    Row(
        Modifier.padding(start = 16.dp, end = 16.dp, top = 12.dp).fillMaxWidth()
            .clip(RoundedCornerShape(12.dp)).background(tl.orange.copy(alpha = 0.12f))
            .padding(start = 14.dp, end = 4.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Icons.Filled.BatteryAlert, null, tint = tl.orange, modifier = Modifier.size(22.dp))
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text("Background reliability at risk", color = tl.text, fontSize = 15.sp, fontWeight = FontWeight.SemiBold)
            Text("Android may pause TerraLink with the screen off.", color = tl.secondary, fontSize = 13.sp)
        }
        Text(
            "Fix", color = tl.accent, fontSize = 15.sp, fontWeight = FontWeight.SemiBold,
            modifier = Modifier.clip(RoundedCornerShape(8.dp)).clickable { BackgroundHealth.askUnrestricted(ctx) }
                .padding(horizontal = 8.dp, vertical = 6.dp),
        )
        IconButton(onClick = { BackgroundHealth.hideBanner(ctx) }) {
            Icon(Icons.Filled.Close, "Hide for a week", tint = tl.secondary, modifier = Modifier.size(18.dp))
        }
    }
}

/** How to stop this phone's maker from closing TerraLink. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun OemGuideSheet(brand: OemBrand, stoppedAt: Long? = null, onDismiss: () -> Unit) {
    val ctx = LocalContext.current
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = tl.bg,
    ) {
        Column(Modifier.verticalScroll(rememberScrollState()).navigationBarsPadding().padding(bottom = 24.dp)) {
            Text(
                "Keep TerraLink running", color = tl.text, fontSize = 20.sp, fontWeight = FontWeight.SemiBold,
                modifier = Modifier.padding(horizontal = 32.dp),
            )
            Text(
                if (stoppedAt != null) {
                    "This phone closed TerraLink on ${Dates.dateTime(stoppedAt)}. Until you opened it again, it couldn't " +
                        "send, receive or pass on messages. To stop that:"
                } else {
                    "${brand.title} phones can close background apps even when Android allows them. To stop that:"
                },
                color = tl.secondary, fontSize = 15.sp, modifier = Modifier.padding(start = 32.dp, end = 32.dp, top = 6.dp, bottom = 12.dp),
            )
            GroupCard {
                brand.steps.forEachIndexed { i, step ->
                    if (i > 0) RowDivider(16.dp)
                    Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp)) {
                        Text("${i + 1}", color = tl.accent, fontSize = 15.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.width(24.dp))
                        Text(step, color = tl.text, fontSize = 15.sp)
                    }
                }
                RowDivider(16.dp)
                ListRow(Icons.Filled.Settings, tl.accent, "Open settings", titleColor = tl.accent, onClick = { brand.open(ctx) })
            }
            SectionFooter("Names differ between versions. TerraLink can't see whether these are switched on.")
        }
    }
}
