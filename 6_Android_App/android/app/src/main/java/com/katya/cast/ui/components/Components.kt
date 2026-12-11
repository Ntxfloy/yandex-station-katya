package com.katya.cast.ui.components

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ArrowDropDown
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextFieldColors
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.katya.cast.ui.theme.KColors
import kotlin.math.log10

@Composable
fun KCard(
    modifier: Modifier = Modifier,
    title: String? = null,
    trailing: (@Composable () -> Unit)? = null,
    content: @Composable ColumnScope.() -> Unit,
) {
    val shape = RoundedCornerShape(14.dp)
    Column(
        modifier
            .fillMaxWidth()
            .clip(shape)
            .background(KColors.Surface)
            .border(1.dp, KColors.Border, shape)
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (title != null || trailing != null) {
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
                if (title != null) {
                    Text(
                        title.uppercase(),
                        color = KColors.Violet,
                        fontSize = 13.sp,
                        fontWeight = FontWeight.Bold,
                        letterSpacing = 0.6.sp,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                }
                trailing?.invoke()
            }
        }
        content()
    }
}

private val BtnShape = RoundedCornerShape(9.dp)
private val BtnPad = PaddingValues(horizontal = 14.dp, vertical = 10.dp)

@Composable
fun AccentButton(text: String, onClick: () -> Unit, modifier: Modifier = Modifier, enabled: Boolean = true, busy: Boolean = false) {
    Button(
        onClick = onClick,
        enabled = enabled && !busy,
        modifier = modifier,
        shape = BtnShape,
        contentPadding = BtnPad,
        colors = ButtonDefaults.buttonColors(
            containerColor = KColors.Accent,
            contentColor = KColors.OnAccent,
            disabledContainerColor = KColors.Sec,
            disabledContentColor = KColors.Muted,
        ),
    ) {
        if (busy) {
            CircularProgressIndicator(Modifier.size(16.dp), color = KColors.Accent, strokeWidth = 2.dp)
            Box(Modifier.size(8.dp))
        }
        Text(text, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
fun SecondaryButton(text: String, onClick: () -> Unit, modifier: Modifier = Modifier, enabled: Boolean = true) {
    Button(
        onClick = onClick,
        enabled = enabled,
        modifier = modifier,
        shape = BtnShape,
        contentPadding = BtnPad,
        border = BorderStroke(1.dp, KColors.Border),
        colors = ButtonDefaults.buttonColors(
            containerColor = KColors.Sec,
            contentColor = KColors.Text,
            disabledContainerColor = KColors.Field,
            disabledContentColor = KColors.Muted,
        ),
    ) {
        Text(text, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
fun DangerButton(text: String, onClick: () -> Unit, modifier: Modifier = Modifier, enabled: Boolean = true) {
    Button(
        onClick = onClick,
        enabled = enabled,
        modifier = modifier,
        shape = BtnShape,
        contentPadding = BtnPad,
        border = BorderStroke(1.dp, KColors.Danger.copy(alpha = 0.3f)),
        colors = ButtonDefaults.buttonColors(
            containerColor = KColors.DangerBg,
            contentColor = KColors.Danger,
            disabledContainerColor = KColors.Field,
            disabledContentColor = KColors.Muted,
        ),
    ) {
        Text(text, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
fun StatusDot(color: Color, size: Dp = 10.dp) {
    Box(
        Modifier
            .size(size + 6.dp)
            .clip(CircleShape)
            .background(color.copy(alpha = 0.18f)),
        contentAlignment = Alignment.Center,
    ) {
        Box(Modifier.size(size).clip(CircleShape).background(color))
    }
}

@Composable
fun Pill(text: String, color: Color) {
    Text(
        text,
        color = color,
        fontSize = 11.sp,
        fontWeight = FontWeight.Bold,
        modifier = Modifier
            .clip(RoundedCornerShape(99.dp))
            .background(color.copy(alpha = 0.14f))
            .padding(horizontal = 9.dp, vertical = 3.dp),
    )
}

@Composable
fun StatChip(label: String, value: String, modifier: Modifier = Modifier, valueColor: Color = KColors.Text) {
    val shape = RoundedCornerShape(12.dp)
    Column(
        modifier
            .clip(shape)
            .background(KColors.Field)
            .border(1.dp, KColors.Border, shape)
            .padding(horizontal = 12.dp, vertical = 9.dp),
    ) {
        Text(label.uppercase(), color = KColors.Muted, fontSize = 10.sp, letterSpacing = 0.5.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        Text(value.ifEmpty { "—" }, color = valueColor, fontSize = 14.sp, fontWeight = FontWeight.Bold, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

/** VU-метр в шкале dBFS (-60..0) по пику из Rust-атомиков. */
@Composable
fun VuMeter(peak: Float, modifier: Modifier = Modifier) {
    val db = if (peak <= 0.00001f) -60f else (20f * log10(peak)).coerceIn(-60f, 0f)
    val target = (db + 60f) / 60f
    val level by animateFloatAsState(target, animationSpec = tween(durationMillis = 70), label = "vu")
    Canvas(modifier.fillMaxWidth().height(14.dp)) {
        val r = CornerRadius(size.height / 2f, size.height / 2f)
        drawRoundRect(color = KColors.Field, cornerRadius = r)
        val w = size.width * level.coerceIn(0f, 1f)
        if (w > 1f) {
            drawRoundRect(
                brush = Brush.horizontalGradient(
                    0.0f to KColors.Accent,
                    0.7f to KColors.Accent,
                    0.9f to KColors.Warn,
                    1.0f to KColors.Danger,
                    startX = 0f,
                    endX = size.width,
                ),
                size = Size(w, size.height),
                cornerRadius = r,
            )
        }
        for (d in listOf(-30f, -18f, -6f)) {
            val x = size.width * (d + 60f) / 60f
            drawLine(KColors.Border, Offset(x, 0f), Offset(x, size.height), strokeWidth = 2f)
        }
    }
}

@Composable
fun WarningBanner(text: String, color: Color = KColors.Warn, modifier: Modifier = Modifier) {
    val shape = RoundedCornerShape(10.dp)
    Text(
        text,
        color = color,
        fontSize = 13.sp,
        modifier = modifier
            .fillMaxWidth()
            .clip(shape)
            .background(color.copy(alpha = 0.10f))
            .border(1.dp, color.copy(alpha = 0.35f), shape)
            .padding(horizontal = 12.dp, vertical = 9.dp),
    )
}

@Composable
fun kFieldColors(): TextFieldColors = OutlinedTextFieldDefaults.colors(
    focusedContainerColor = KColors.Field,
    unfocusedContainerColor = KColors.Field,
    disabledContainerColor = KColors.Field,
    focusedBorderColor = KColors.Accent,
    unfocusedBorderColor = KColors.Border,
    focusedTextColor = KColors.Text,
    unfocusedTextColor = KColors.Text,
    cursorColor = KColors.Accent,
    focusedLabelColor = KColors.Accent,
    unfocusedLabelColor = KColors.Muted,
    focusedPlaceholderColor = KColors.Muted,
    unfocusedPlaceholderColor = KColors.Muted,
)

@Composable
fun kSliderColors() = SliderDefaults.colors(
    thumbColor = KColors.Accent,
    activeTrackColor = KColors.Accent,
    inactiveTrackColor = KColors.Border,
    activeTickColor = KColors.OnAccent.copy(alpha = 0.4f),
    inactiveTickColor = KColors.Muted.copy(alpha = 0.4f),
    disabledThumbColor = KColors.Muted,
    disabledActiveTrackColor = KColors.Muted,
)

@Composable
fun SwitchRow(label: String, checked: Boolean, onChange: (Boolean) -> Unit, sub: String? = null, enabled: Boolean = true) {
    Row(
        Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(8.dp))
            .clickable(enabled = enabled) { onChange(!checked) }
            .padding(vertical = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text(label, color = if (enabled) KColors.Text else KColors.Muted, fontSize = 14.sp, fontWeight = FontWeight.Medium)
            if (sub != null) Text(sub, color = KColors.Muted, fontSize = 12.sp)
        }
        Switch(
            checked = checked,
            onCheckedChange = onChange,
            enabled = enabled,
            colors = SwitchDefaults.colors(
                checkedThumbColor = KColors.OnAccent,
                checkedTrackColor = KColors.Accent,
                uncheckedThumbColor = KColors.Muted,
                uncheckedTrackColor = KColors.Field,
                uncheckedBorderColor = KColors.Border,
            ),
        )
    }
}

/** Простой выпадающий список (ключ -> подпись). */
@Composable
fun DropdownPicker(value: String, options: List<Pair<String, String>>, onPick: (String) -> Unit, modifier: Modifier = Modifier, enabled: Boolean = true) {
    var open by remember { mutableStateOf(false) }
    Box(modifier) {
        OutlinedButton(
            onClick = { open = true },
            enabled = enabled,
            modifier = Modifier.fillMaxWidth(),
            shape = BtnShape,
            border = BorderStroke(1.dp, KColors.Border),
            colors = ButtonDefaults.outlinedButtonColors(containerColor = KColors.Field, contentColor = KColors.Text),
            contentPadding = PaddingValues(horizontal = 12.dp, vertical = 10.dp),
        ) {
            Text(
                options.firstOrNull { it.first == value }?.second ?: value.ifEmpty { "—" },
                modifier = Modifier.weight(1f),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Icon(Icons.Filled.ArrowDropDown, contentDescription = null, tint = KColors.Muted)
        }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }, modifier = Modifier.heightIn(max = 380.dp).background(KColors.Surface)) {
            options.forEach { (key, label) ->
                DropdownMenuItem(
                    text = { Text(label, color = if (key == value) KColors.Accent else KColors.Text, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                    onClick = {
                        open = false
                        onPick(key)
                    },
                )
            }
        }
    }
}
