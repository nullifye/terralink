package my.rfhn.app.terralink.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Text
import androidx.compose.material3.VerticalDivider
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties

/** A button in an [IosAlert] footer. */
data class AlertAction(
    val label: String,
    val bold: Boolean = false,
    val destructive: Boolean = false,
    val enabled: Boolean = true,
    val onClick: () -> Unit,
)

/**
 * iOS-style alert: compact rounded card, centred bold title and small message, optional content
 * (e.g. [IosFieldGroup]) and full-width buttons separated by hairlines.
 */
@Composable
fun IosAlert(
    title: String,
    message: String? = null,
    onDismiss: () -> Unit,
    actions: List<AlertAction>,
    content: (@Composable ColumnScope.() -> Unit)? = null,
) {
    Dialog(onDismissRequest = onDismiss, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Column(
            Modifier.width(290.dp).clip(RoundedCornerShape(14.dp))
                .background(if (tl.dark) Color(0xFF2C2C2E) else Color(0xFFF2F2F2)),
        ) {
            Column(
                Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 20.dp, bottom = 16.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Text(title, color = tl.text, fontSize = 17.sp, fontWeight = FontWeight.SemiBold, textAlign = TextAlign.Center)
                if (message != null) {
                    Text(
                        message, color = tl.text, fontSize = 13.sp, lineHeight = 17.sp, textAlign = TextAlign.Center,
                        modifier = Modifier.padding(top = 4.dp),
                    )
                }
                if (content != null) {
                    Column(Modifier.fillMaxWidth().padding(top = 14.dp), content = content)
                }
            }
            HorizontalDivider(thickness = 0.5.dp, color = tl.separator)
            Row(Modifier.fillMaxWidth().height(IntrinsicSize.Min)) {
                actions.forEachIndexed { i, a ->
                    if (i > 0) VerticalDivider(Modifier.fillMaxHeight(), thickness = 0.5.dp, color = tl.separator)
                    Box(
                        Modifier.weight(1f).height(46.dp).clickable(enabled = a.enabled, onClick = a.onClick),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            a.label,
                            fontSize = 17.sp,
                            fontWeight = if (a.bold) FontWeight.SemiBold else FontWeight.Normal,
                            color = when {
                                !a.enabled -> tl.secondary.copy(alpha = 0.5f)
                                a.destructive -> tl.red
                                else -> tl.accent
                            },
                        )
                    }
                }
            }
        }
    }
}

/** One field of an [IosFieldGroup]. */
data class IosField(
    val value: String,
    val onValueChange: (String) -> Unit,
    val placeholder: String,
    val keyboard: KeyboardOptions = KeyboardOptions.Default,
    val actions: KeyboardActions = KeyboardActions.Default,
    val modifier: Modifier = Modifier,
)

/** iOS alert text fields: stacked in one rounded, bordered block with hairlines between them. */
@Composable
fun IosFieldGroup(fields: List<IosField>) {
    val shape = RoundedCornerShape(8.dp)
    Column(
        Modifier.fillMaxWidth().clip(shape)
            .background(if (tl.dark) Color(0xFF1C1C1E) else Color.White)
            .border(0.5.dp, tl.separator, shape),
    ) {
        fields.forEachIndexed { i, f ->
            if (i > 0) HorizontalDivider(thickness = 0.5.dp, color = tl.separator)
            BasicTextField(
                value = f.value,
                onValueChange = f.onValueChange,
                singleLine = true,
                textStyle = TextStyle(color = tl.text, fontSize = 15.sp),
                cursorBrush = SolidColor(tl.accent),
                keyboardOptions = f.keyboard,
                keyboardActions = f.actions,
                modifier = f.modifier.fillMaxWidth(),
                decorationBox = { inner ->
                    Box(Modifier.fillMaxWidth().padding(horizontal = 10.dp, vertical = 9.dp)) {
                        if (f.value.isEmpty()) Text(f.placeholder, color = tl.secondary.copy(alpha = 0.7f), fontSize = 15.sp)
                        inner()
                    }
                },
            )
        }
    }
}
