package com.katya.eq.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.drag
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextFieldColors
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.BiasAlignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.util.Locale
import kotlin.math.abs
import kotlin.math.ln
import kotlin.math.min
import kotlin.math.roundToInt

@Composable
fun KCard(modifier: Modifier = Modifier, title: String? = null, trailing: (@Composable () -> Unit)? = null, content: @Composable ColumnScope.() -> Unit) {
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
                    Text(title.uppercase(), color = KColors.Violet, fontSize = 13.sp, fontWeight = FontWeight.Bold, letterSpacing = 0.6.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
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
        onClick = onClick, enabled = enabled && !busy, modifier = modifier, shape = BtnShape, contentPadding = BtnPad,
        colors = ButtonDefaults.buttonColors(containerColor = KColors.Accent, contentColor = KColors.OnAccent, disabledContainerColor = KColors.Sec, disabledContentColor = KColors.Muted),
    ) {
        if (busy) {
            CircularProgressIndicator(Modifier.height(16.dp), color = KColors.Accent, strokeWidth = 2.dp)
            Box(Modifier.padding(4.dp))
        }
        Text(text, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
fun SecondaryButton(text: String, onClick: () -> Unit, modifier: Modifier = Modifier, enabled: Boolean = true) {
    Button(
        onClick = onClick, enabled = enabled, modifier = modifier, shape = BtnShape, contentPadding = BtnPad, border = BorderStroke(1.dp, KColors.Border),
        colors = ButtonDefaults.buttonColors(containerColor = KColors.Sec, contentColor = KColors.Text, disabledContainerColor = KColors.Field, disabledContentColor = KColors.Muted),
    ) { Text(text, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis) }
}

@Composable
fun DangerButton(text: String, onClick: () -> Unit, modifier: Modifier = Modifier, enabled: Boolean = true) {
    Button(
        onClick = onClick, enabled = enabled, modifier = modifier, shape = BtnShape, contentPadding = BtnPad, border = BorderStroke(1.dp, KColors.Danger.copy(alpha = 0.3f)),
        colors = ButtonDefaults.buttonColors(containerColor = KColors.DangerBg, contentColor = KColors.Danger, disabledContainerColor = KColors.Field, disabledContentColor = KColors.Muted),
    ) { Text(text, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis) }
}

@Composable
fun ChoiceChip(text: String, selected: Boolean, modifier: Modifier = Modifier, onClick: () -> Unit) {
    Button(
        onClick = onClick, modifier = modifier, shape = BtnShape, contentPadding = PaddingValues(horizontal = 6.dp, vertical = 9.dp),
        border = BorderStroke(1.dp, if (selected) KColors.Accent else KColors.Border),
        colors = ButtonDefaults.buttonColors(containerColor = if (selected) KColors.AccentBg else KColors.Field, contentColor = if (selected) KColors.Accent else KColors.Text),
    ) { Text(text, fontSize = 12.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis) }
}

@Composable
fun Pill(text: String, color: Color) {
    Text(
        text, color = color, fontSize = 11.sp, fontWeight = FontWeight.Bold, maxLines = 1,
        modifier = Modifier
            .clip(RoundedCornerShape(99.dp))
            .background(color.copy(alpha = 0.14f))
            .padding(horizontal = 9.dp, vertical = 3.dp),
    )
}

@Composable
fun WarningBanner(text: String, color: Color = KColors.Warn, modifier: Modifier = Modifier) {
    val shape = RoundedCornerShape(10.dp)
    Text(
        text, color = color, fontSize = 13.sp,
        modifier = modifier
            .fillMaxWidth()
            .clip(shape)
            .background(color.copy(alpha = 0.10f))
            .border(1.dp, color.copy(alpha = 0.35f), shape)
            .padding(horizontal = 12.dp, vertical = 9.dp),
    )
}

@Composable
fun SwitchRow(label: String, checked: Boolean, onChange: (Boolean) -> Unit, sub: String? = null) {
    Row(
        Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(8.dp))
            .clickable { onChange(!checked) }
            .padding(vertical = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text(label, color = KColors.Text, fontSize = 14.sp, fontWeight = FontWeight.Medium)
            if (sub != null) Text(sub, color = KColors.Muted, fontSize = 12.sp)
        }
        Switch(
            checked = checked, onCheckedChange = onChange,
            colors = SwitchDefaults.colors(checkedThumbColor = KColors.OnAccent, checkedTrackColor = KColors.Accent, uncheckedThumbColor = KColors.Muted, uncheckedTrackColor = KColors.Field, uncheckedBorderColor = KColors.Border),
        )
    }
}

@Composable
fun kFieldColors(): TextFieldColors = OutlinedTextFieldDefaults.colors(
    focusedContainerColor = KColors.Field, unfocusedContainerColor = KColors.Field,
    focusedBorderColor = KColors.Accent, unfocusedBorderColor = KColors.Border,
    focusedTextColor = KColors.Text, unfocusedTextColor = KColors.Text, cursorColor = KColors.Accent,
    focusedLabelColor = KColors.Accent, unfocusedLabelColor = KColors.Muted,
    focusedPlaceholderColor = KColors.Muted, unfocusedPlaceholderColor = KColors.Muted,
)

@Composable
fun kSliderColors() = SliderDefaults.colors(thumbColor = KColors.Accent, activeTrackColor = KColors.Accent, inactiveTrackColor = KColors.Border, disabledThumbColor = KColors.Muted, disabledActiveTrackColor = KColors.Muted)

@Composable
fun LabeledSlider(
    label: String,
    valueText: String,
    value: Float,
    range: ClosedFloatingPointRange<Float>,
    quant: Float,
    onChange: (Float) -> Unit,
    sub: String? = null,
    enabled: Boolean = true,
) {
    Column {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
            Text(label, color = if (enabled) KColors.Text else KColors.Muted, fontSize = 14.sp, fontWeight = FontWeight.Medium)
            Text(valueText, color = if (enabled) KColors.Accent else KColors.Muted, fontWeight = FontWeight.Bold, fontSize = 14.sp)
        }
        if (sub != null) Text(sub, color = KColors.Muted, fontSize = 12.sp)
        Slider(
            value = value.coerceIn(range.start, range.endInclusive),
            onValueChange = { onChange((it / quant).roundToInt() * quant) },
            valueRange = range,
            enabled = enabled,
            colors = kSliderColors(),
        )
    }
}

fun fmtDb(v: Float): String = when {
    abs(v) < 0.05f -> "0 дБ"
    v > 0f -> String.format(Locale.US, "+%.1f дБ", v)
    else -> String.format(Locale.US, "−%.1f дБ", -v)
}

private fun fmtShort(v: Float): String = when {
    abs(v) < 0.05f -> "0"
    v % 1f == 0f -> (if (v > 0) "+" else "−") + abs(v).roundToInt()
    else -> (if (v > 0) "+" else "−") + String.format(Locale.US, "%.1f", abs(v))
}

/** Вертикальный фейдер: относительный драг (тап не дёргает), двойной тап — 0 дБ, шаг 0.5 дБ. */
@Composable
fun EqFader(value: Float, label: String, range: Float, onChange: (Float) -> Unit, modifier: Modifier = Modifier, dim: Boolean = false) {
    val cur by rememberUpdatedState(value)
    val cb by rememberUpdatedState(onChange)
    val accent = if (dim) KColors.Muted else KColors.Accent
    Column(modifier, horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(fmtShort(value), color = if (abs(value) < 0.05f) KColors.Muted else accent, fontSize = 10.sp, fontWeight = FontWeight.Bold, maxLines = 1)
        Box(
            Modifier
                .weight(1f)
                .fillMaxWidth()
                .pointerInput(range) {
                    var lastTap = 0L
                    awaitEachGesture {
                        val down = awaitFirstDown(requireUnconsumed = false)
                        down.consume()
                        if (down.uptimeMillis - lastTap < 320L) {
                            lastTap = 0L
                            cb(0f)
                            waitForUpOrCancellation()
                            return@awaitEachGesture
                        }
                        lastTap = down.uptimeMillis
                        val start = cur
                        val startY = down.position.y
                        val usable = (size.height - 10.dp.toPx()).coerceAtLeast(1f)
                        val slop = 6.dp.toPx()
                        var moved = false
                        drag(down.id) { ch ->
                            val dy = ch.position.y - startY
                            if (abs(dy) > slop) moved = true
                            if (moved) {
                                val v = (start - dy / usable * 2f * range).coerceIn(-range, range)
                                cb((v * 2f).roundToInt() / 2f)
                            }
                            ch.consume()
                        }
                        if (moved) lastTap = 0L
                    }
                }
                .drawBehind {
                    val w = size.width
                    val h = size.height
                    val cx = w / 2f
                    val th = 10.dp.toPx()
                    val track = 4.dp.toPx()
                    val usable = (h - th).coerceAtLeast(1f)
                    fun yOf(db: Float) = th / 2f + usable * (1f - (db + range) / (2f * range))
                    drawRoundRect(KColors.Field, topLeft = Offset(cx - track / 2f, th / 2f), size = Size(track, usable), cornerRadius = CornerRadius(track / 2f))
                    for (d in listOf(-range, -range / 2f, 0f, range / 2f, range)) {
                        val y = yOf(d)
                        drawLine(if (d == 0f) KColors.Muted.copy(alpha = 0.7f) else KColors.Border, Offset(cx - w * 0.3f, y), Offset(cx + w * 0.3f, y), strokeWidth = 1.dp.toPx())
                    }
                    val y0 = yOf(0f)
                    val yv = yOf(value.coerceIn(-range, range))
                    drawRect(accent, topLeft = Offset(cx - track / 2f, min(y0, yv)), size = Size(track, abs(yv - y0)))
                    val tw = min(w * 0.72f, 26.dp.toPx())
                    drawRoundRect(accent, topLeft = Offset(cx - tw / 2f, yv - th / 2f), size = Size(tw, th), cornerRadius = CornerRadius(3.dp.toPx()))
                    drawLine(KColors.OnAccent, Offset(cx - tw * 0.3f, yv), Offset(cx + tw * 0.3f, yv), strokeWidth = 1.5.dp.toPx())
                },
        )
        Text(label, color = KColors.Muted, fontSize = 10.sp, maxLines = 1)
    }
}

private val CURVE_LABELS = listOf(20f to "20", 100f to "100", 1000f to "1k", 10000f to "10k", 20000f to "20k")

private fun logX(f: Float): Float = (ln(f / 20f) / ln(1000f)).coerceIn(0f, 1f)

/** Итоговая АЧХ (сплошная) + вклад AutoEq (пунктир). */
@Composable
fun EqCurve(freqs: List<Float>, db: List<Float>, autoeqDb: List<Float>, dim: Boolean) {
    val line = if (dim) KColors.Muted else KColors.Accent
    val range = 15f
    Column {
        Canvas(
            Modifier
                .fillMaxWidth()
                .height(160.dp)
                .clip(RoundedCornerShape(10.dp))
                .background(KColors.Field),
        ) {
            val w = size.width
            val h = size.height
            val pad = 8.dp.toPx()
            fun yOf(v: Float) = h / 2f - (v.coerceIn(-range, range) / range) * (h / 2f - pad)
            for (d in listOf(-12f, -6f, 0f, 6f, 12f)) {
                drawLine(if (d == 0f) KColors.Muted.copy(alpha = 0.5f) else KColors.Border, Offset(0f, yOf(d)), Offset(w, yOf(d)), strokeWidth = 1.dp.toPx())
            }
            for (f in listOf(50f, 100f, 200f, 500f, 1000f, 2000f, 5000f, 10000f)) {
                val x = logX(f) * w
                drawLine(KColors.Border.copy(alpha = 0.6f), Offset(x, 0f), Offset(x, h), strokeWidth = 1f)
            }
            fun pathOf(vals: List<Float>): Path? {
                if (freqs.size < 2 || vals.size != freqs.size) return null
                val p = Path()
                for (i in freqs.indices) {
                    val x = logX(freqs[i]) * w
                    val y = yOf(vals[i])
                    if (i == 0) p.moveTo(x, y) else p.lineTo(x, y)
                }
                return p
            }
            pathOf(autoeqDb)?.let {
                drawPath(it, KColors.Violet.copy(alpha = 0.8f), style = Stroke(width = 1.5.dp.toPx(), pathEffect = PathEffect.dashPathEffect(floatArrayOf(8f, 8f))))
            }
            pathOf(db)?.let { p ->
                val fill = Path().apply {
                    moveTo(logX(freqs.first()) * w, yOf(0f))
                    for (i in freqs.indices) lineTo(logX(freqs[i]) * w, yOf(db[i]))
                    lineTo(logX(freqs.last()) * w, yOf(0f))
                    close()
                }
                drawPath(fill, line.copy(alpha = 0.15f))
                drawPath(p, line, style = Stroke(width = 2.5.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round))
            }
        }
        Box(
            Modifier
                .fillMaxWidth()
                .height(16.dp),
        ) {
            CURVE_LABELS.forEach { (f, t) ->
                Text(t, color = KColors.Muted, fontSize = 10.sp, modifier = Modifier.align(BiasAlignment(logX(f) * 2f - 1f, 0f)))
            }
        }
    }
}
