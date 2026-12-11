package com.katya.cast.ui.screens

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.drag
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Slider
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.BiasAlignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.katya.cast.core.EqSettings
import com.katya.cast.core.EqState
import com.katya.cast.ui.EqViewModel
import com.katya.cast.ui.MainViewModel
import com.katya.cast.ui.components.DangerButton
import com.katya.cast.ui.components.KCard
import com.katya.cast.ui.components.Pill
import com.katya.cast.ui.components.SecondaryButton
import com.katya.cast.ui.components.SwitchRow
import com.katya.cast.ui.components.VuMeter
import com.katya.cast.ui.components.WarningBanner
import com.katya.cast.ui.components.kFieldColors
import com.katya.cast.ui.components.kSliderColors
import com.katya.cast.ui.theme.KColors
import java.util.Locale
import kotlin.math.abs
import kotlin.math.ln
import kotlin.math.min
import kotlin.math.roundToInt

private val CURVE_LABELS = listOf(20f to "20", 100f to "100", 1000f to "1k", 10000f to "10k", 20000f to "20k")
private val BAND_HZ = listOf(31f, 62f, 125f, 250f, 500f, 1000f, 2000f, 4000f, 8000f, 16000f)
private val HPF_OPTIONS = listOf(0f, 30f, 45f, 60f, 80f, 100f, 120f, 150f)

@Composable
fun EqTab(eq: EqViewModel, vm: MainViewModel) {
    val st by eq.state.collectAsStateWithLifecycle()
    val builtin by eq.builtin.collectAsStateWithLifecycle()
    val user by eq.user.collectAsStateWithLifecycle()
    val m by vm.metrics.collectAsStateWithLifecycle()
    val stream by vm.stream.collectAsStateWithLifecycle()
    var saveDialog by rememberSaveable { mutableStateOf(false) }

    val s = st.settings
    val all = builtin + user
    val active = all.firstOrNull { it.settings.sameSound(s) }

    Column(
        Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp, vertical = 14.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Text("Эквалайзер", color = KColors.Text, fontSize = 19.sp, fontWeight = FontWeight.Bold)
            Pill(if (s.enabled) "ВКЛ" else "ВЫКЛ", if (s.enabled) KColors.Accent else KColors.Muted)
            Spacer(Modifier.weight(1f))
            if (stream.running) Pill(if (m.silent) "ТИШИНА" else "LIVE", if (m.silent) KColors.Warn else KColors.Accent)
        }

        KCard(title = "АЧХ", trailing = { Text(active?.name ?: "Свой", color = KColors.Accent, fontSize = 13.sp, fontWeight = FontWeight.Bold) }) {
            SwitchRow(
                label = "Эквалайзер включён",
                sub = "Выключите для сравнения А/Б: переход плавный, без щелчков",
                checked = s.enabled,
                onChange = eq::setEnabled,
            )
            EqCurve(st)
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                Text("подъём ${fmtDb(st.peakDb)}", color = KColors.Muted, fontSize = 12.sp)
                Text(
                    if (s.enabled && s.autoHeadroom) "авто-запас ${fmtDb(st.headroomDb)}" else "предусиление ${fmtDb(st.effectivePreampDb)}",
                    color = KColors.Muted,
                    fontSize = 12.sp,
                )
            }
            if (stream.running) {
                VuMeter(m.outPeak)
                Text("Уровень на выходе к Станции (после EQ и лимитера)", color = KColors.Muted, fontSize = 12.sp)
            } else {
                Text("Запустите трансляцию на вкладке «Пульт» — изменения слышно сразу, на лету.", color = KColors.Muted, fontSize = 12.sp)
            }
            if (s.enabled && !s.autoHeadroom && st.peakDb + s.preampDb > 3f) {
                WarningBanner("Авто-запас выключен: подъём ${fmtDb(st.peakDb + s.preampDb)} на громких треках уйдёт в лимитер и может хрипеть.")
            }
        }

        KCard(title = "Пресеты") {
            if (all.isEmpty()) {
                Text("Загружаю пресеты…", color = KColors.Muted, fontSize = 13.sp)
            }
            all.chunked(3).forEach { row ->
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    row.forEach { p ->
                        ChoiceChip(
                            text = if (p.builtin) p.name else "★ ${p.name}",
                            selected = p.id == active?.id,
                            modifier = Modifier.weight(1f),
                        ) { eq.applyPreset(p) }
                    }
                    repeat(3 - row.size) { Spacer(Modifier.weight(1f)) }
                }
            }
            active?.hint?.takeIf { it.isNotEmpty() }?.let { Text(it, color = KColors.Muted, fontSize = 12.sp) }
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                SecondaryButton("Сохранить как свой", onClick = { saveDialog = true }, modifier = Modifier.weight(1f))
                SecondaryButton("Сброс", onClick = eq::resetFlat)
            }
            if (active != null && !active.builtin) {
                DangerButton("Удалить «${active.name}»", onClick = { eq.deleteUserPreset(active) }, modifier = Modifier.fillMaxWidth())
            }
        }

        KCard(title = "10 полос", trailing = { Text("±12 дБ", color = KColors.Muted, fontSize = 12.sp) }) {
            Row(
                Modifier
                    .fillMaxWidth()
                    .height(220.dp),
                horizontalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                s.bands.forEachIndexed { i, db ->
                    EqFader(
                        value = db,
                        label = EqSettings.BAND_LABELS.getOrElse(i) { "" },
                        enabled = s.enabled,
                        onChange = { v -> eq.setBand(i, v) },
                        modifier = Modifier
                            .weight(1f)
                            .fillMaxHeight(),
                    )
                }
            }
            Text(
                "Тяните полосу вверх/вниз, двойной тап — сброс в 0. Самый низ (31–62 Гц) маленький динамик Станции почти не играет: его подъём только съест запас. Для «жирного» низа крутите 125–250 Гц, Бас-буст и Виртуальный бас.",
                color = KColors.Muted,
                fontSize = 12.sp,
            )
        }

        KCard(title = "Бас и верха") {
            LabeledSlider("Бас-буст", fmtDb(s.bassDb), s.bassDb, 0f..12f, 0.5f, eq::setBass, "Мягкий low-shelf: поднимает весь низ ниже выбранной частоты")
            LabeledSlider("Частота баса", "${s.bassHz.roundToInt()} Гц", s.bassHz, 40f..250f, 5f, eq::setBassHz, null, enabled = s.bassDb > 0f)
            LabeledSlider(
                "Виртуальный бас",
                "${(s.virtualBass * 100).roundToInt()}%",
                s.virtualBass,
                0f..1f,
                0.05f,
                eq::setVirtualBass,
                "Психоакустика: из баса рождаются гармоники, и мозг «слышит» низ там, где динамик его физически не тянет",
            )
            LabeledSlider("Верха (7.5 кГц)", fmtDb(s.trebleDb), s.trebleDb, -12f..12f, 0.5f, eq::setTreble, "Воздух и детальность; в минус — если режет слух")
        }

        KCard(title = "Защита и уровень") {
            Text("Срез инфрабаса (защита динамика)", color = KColors.Text, fontSize = 14.sp, fontWeight = FontWeight.Medium)
            Text("Убирает то, что динамик всё равно не сыграет: меньше хрипа и дребезга, бас чище и громче", color = KColors.Muted, fontSize = 12.sp)
            HPF_OPTIONS.chunked(4).forEach { row ->
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    row.forEach { hz ->
                        ChoiceChip(
                            text = if (hz == 0f) "Выкл" else "${hz.roundToInt()} Гц",
                            selected = abs(s.hpfHz - hz) < 0.5f,
                            modifier = Modifier.weight(1f),
                        ) { eq.setHpf(hz) }
                    }
                }
            }
            SwitchRow(
                label = "Авто-запас (антиклип)",
                sub = "Опускает общий уровень на пик подъёма — буст не хрипит. Громкость верните ползунком Станции или RMS-автоуровнем",
                checked = s.autoHeadroom,
                onChange = eq::setAutoHeadroom,
            )
            LabeledSlider("Предусиление", fmtDb(s.preampDb), s.preampDb, -12f..6f, 0.5f, eq::setPreamp, "Ручная подстройка уровня после эквалайзера")
        }
        Spacer(Modifier.height(8.dp))
    }

    if (saveDialog) {
        SavePresetDialog(
            initial = active?.takeIf { !it.builtin }?.name.orEmpty(),
            onDismiss = { saveDialog = false },
            onSave = { name ->
                saveDialog = false
                eq.saveUserPreset(name)
            },
        )
    }
}

private fun fmtDb(v: Float): String = when {
    abs(v) < 0.05f -> "0 дБ"
    v > 0f -> String.format(Locale.US, "+%.1f дБ", v)
    else -> String.format(Locale.US, "−%.1f дБ", -v)
}

private fun fmtShort(v: Float): String = when {
    abs(v) < 0.05f -> "0"
    v > 0f -> if (v % 1f == 0f) "+${v.roundToInt()}" else String.format(Locale.US, "+%.1f", v)
    else -> if (v % 1f == 0f) "−${(-v).roundToInt()}" else String.format(Locale.US, "−%.1f", -v)
}

private fun logX(f: Float): Float = (ln(f / 20f) / ln(1000f)).coerceIn(0f, 1f)

@Composable
private fun EqCurve(st: EqState) {
    val on = st.settings.enabled
    val line = if (on) KColors.Accent else KColors.Muted
    val range = 15f
    Column {
        Canvas(
            Modifier
                .fillMaxWidth()
                .height(150.dp)
                .clip(RoundedCornerShape(10.dp))
                .background(KColors.Field),
        ) {
            val w = size.width
            val h = size.height
            val pad = 8.dp.toPx()
            fun yOf(db: Float) = h / 2f - (db.coerceIn(-range, range) / range) * (h / 2f - pad)
            for (d in listOf(-12f, -6f, 0f, 6f, 12f)) {
                drawLine(
                    if (d == 0f) KColors.Muted.copy(alpha = 0.5f) else KColors.Border,
                    Offset(0f, yOf(d)),
                    Offset(w, yOf(d)),
                    strokeWidth = 1.dp.toPx(),
                )
            }
            for (f in listOf(50f, 100f, 200f, 500f, 1000f, 2000f, 5000f, 10000f)) {
                val x = logX(f) * w
                drawLine(KColors.Border.copy(alpha = 0.6f), Offset(x, 0f), Offset(x, h), strokeWidth = 1f)
            }
            val fr = st.freqs
            val cv = st.curve
            if (fr.size >= 2 && fr.size == cv.size) {
                val p = Path()
                val fill = Path()
                val y0 = yOf(0f)
                for (i in fr.indices) {
                    val x = logX(fr[i]) * w
                    val y = yOf(cv[i])
                    if (i == 0) {
                        p.moveTo(x, y)
                        fill.moveTo(x, y0)
                        fill.lineTo(x, y)
                    } else {
                        p.lineTo(x, y)
                        fill.lineTo(x, y)
                    }
                }
                fill.lineTo(logX(fr.last()) * w, y0)
                fill.close()
                drawPath(fill, line.copy(alpha = 0.16f))
                drawPath(p, line, style = Stroke(width = 2.5.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round))
                // точки на центрах полос
                for (bf in BAND_HZ) {
                    val idx = fr.indices.minByOrNull { abs(ln(fr[it] / bf)) } ?: continue
                    drawCircle(line, radius = 3.dp.toPx(), center = Offset(logX(bf) * w, yOf(cv[idx])))
                }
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

/** Вертикальный фейдер ±12 дБ: относительный драг (тап не дёргает значение), двойной тап — 0 дБ, шаг 0.5 дБ. */
@Composable
private fun EqFader(value: Float, label: String, enabled: Boolean, onChange: (Float) -> Unit, modifier: Modifier = Modifier) {
    val cur by rememberUpdatedState(value)
    val cb by rememberUpdatedState(onChange)
    val accent = if (enabled) KColors.Accent else KColors.Muted
    Column(modifier, horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(fmtShort(value), color = if (abs(value) < 0.05f) KColors.Muted else accent, fontSize = 10.sp, fontWeight = FontWeight.Bold, maxLines = 1)
        Box(
            Modifier
                .weight(1f)
                .fillMaxWidth()
                .pointerInput(Unit) {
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
                                val v = (start - dy / usable * 24f).coerceIn(-12f, 12f)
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
                    fun yOf(db: Float) = th / 2f + usable * (1f - (db + 12f) / 24f)
                    drawRoundRect(KColors.Field, topLeft = Offset(cx - track / 2f, th / 2f), size = Size(track, usable), cornerRadius = CornerRadius(track / 2f))
                    for (d in listOf(-12f, -6f, 0f, 6f, 12f)) {
                        val y = yOf(d)
                        drawLine(
                            if (d == 0f) KColors.Muted.copy(alpha = 0.7f) else KColors.Border,
                            Offset(cx - w * 0.3f, y),
                            Offset(cx + w * 0.3f, y),
                            strokeWidth = 1.dp.toPx(),
                        )
                    }
                    val y0 = yOf(0f)
                    val yv = yOf(value.coerceIn(-12f, 12f))
                    drawRect(accent, topLeft = Offset(cx - track / 2f, min(y0, yv)), size = Size(track, abs(yv - y0)))
                    val tw = min(w * 0.72f, 26.dp.toPx())
                    drawRoundRect(accent, topLeft = Offset(cx - tw / 2f, yv - th / 2f), size = Size(tw, th), cornerRadius = CornerRadius(3.dp.toPx()))
                    drawLine(KColors.OnAccent, Offset(cx - tw * 0.3f, yv), Offset(cx + tw * 0.3f, yv), strokeWidth = 1.5.dp.toPx())
                },
        )
        Text(label, color = KColors.Muted, fontSize = 10.sp, maxLines = 1)
    }
}

@Composable
private fun LabeledSlider(
    label: String,
    valueText: String,
    value: Float,
    range: ClosedFloatingPointRange<Float>,
    quant: Float,
    onChange: (Float) -> Unit,
    sub: String?,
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

@Composable
private fun ChoiceChip(text: String, selected: Boolean, modifier: Modifier = Modifier, onClick: () -> Unit) {
    Button(
        onClick = onClick,
        modifier = modifier,
        shape = RoundedCornerShape(9.dp),
        contentPadding = PaddingValues(horizontal = 6.dp, vertical = 9.dp),
        border = BorderStroke(1.dp, if (selected) KColors.Accent else KColors.Border),
        colors = ButtonDefaults.buttonColors(
            containerColor = if (selected) KColors.AccentBg else KColors.Field,
            contentColor = if (selected) KColors.Accent else KColors.Text,
        ),
    ) {
        Text(text, fontSize = 12.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
private fun SavePresetDialog(initial: String, onDismiss: () -> Unit, onSave: (String) -> Unit) {
    var name by rememberSaveable { mutableStateOf(initial) }
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = KColors.Surface,
        titleContentColor = KColors.Text,
        textContentColor = KColors.Text,
        title = { Text("Свой пресет", fontWeight = FontWeight.Bold) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(
                    value = name,
                    onValueChange = { name = it.take(24) },
                    singleLine = true,
                    label = { Text("Название") },
                    colors = kFieldColors(),
                    modifier = Modifier.fillMaxWidth(),
                )
                Text("То же имя перезапишет старый пресет. Хранится на телефоне.", color = KColors.Muted, fontSize = 12.sp)
            }
        },
        confirmButton = {
            TextButton(onClick = { onSave(name) }, enabled = name.isNotBlank()) {
                Text("Сохранить", color = if (name.isNotBlank()) KColors.Accent else KColors.Muted, fontWeight = FontWeight.Bold)
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("Отмена", color = KColors.Muted) }
        },
    )
}
