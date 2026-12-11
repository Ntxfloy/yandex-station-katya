package com.katya.eq.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.katya.eq.EqRuntime
import com.katya.eq.core.EqSettings
import kotlin.math.abs
import kotlin.math.roundToInt

@Composable
fun EqScreen() {
    val st by EqRuntime.state.collectAsStateWithLifecycle()
    val profile = st.active
    val s = profile.settings
    val plan = st.plan

    Column(
        Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp, vertical = 14.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text("Katya EQ", color = KColors.Text, fontSize = 22.sp, fontWeight = FontWeight.Bold)
                Text("${st.device.label} · «${profile.name}»", color = KColors.Muted, fontSize = 13.sp, maxLines = 1)
            }
            Switch(
                checked = st.enabled,
                onCheckedChange = EqRuntime::setEnabled,
                colors = SwitchDefaults.colors(checkedThumbColor = KColors.OnAccent, checkedTrackColor = KColors.Accent, uncheckedThumbColor = KColors.Muted, uncheckedTrackColor = KColors.Field, uncheckedBorderColor = KColors.Border),
            )
        }

        st.coreError?.let { WarningBanner(it, KColors.Danger) }
        if (st.enabled) {
            st.engine.error?.let { WarningBanner(it) }
            if (st.engine.active && !st.engine.hasControl) {
                WarningBanner("Эффект перехватил другой эквалайзер (встроенный в плеер, Dolby/Dirac и т.п.). Выключите его — Katya EQ заберёт управление сам.")
            }
            if (st.mode == EqRuntime.MODE_SESSIONS && st.sessions.isEmpty()) {
                WarningBanner("Режим «По приложениям»: жду, пока плеер сообщит свою аудио-сессию. Перезапустите воспроизведение.")
            }
        }

        KCard(title = "АЧХ", trailing = { Text(st.activePreset?.name ?: "Свой", color = KColors.Accent, fontSize = 13.sp, fontWeight = FontWeight.Bold) }) {
            EqCurve(plan?.freqs.orEmpty(), plan?.curveDb.orEmpty(), plan?.autoeqDb.orEmpty(), dim = !st.enabled)
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                Text("подъём ${fmtDb(plan?.peakDb ?: 0f)}", color = KColors.Muted, fontSize = 12.sp)
                Text(if (s.autoHeadroom) "авто-запас ${fmtDb(plan?.headroomDb ?: 0f)}" else "без авто-запаса", color = KColors.Muted, fontSize = 12.sp)
            }
            profile.autoEq?.let {
                Text("Пунктир — коррекция AutoEq «${it.name}» (${(s.autoeqStrength * 100).roundToInt()}%)", color = KColors.Violet, fontSize = 12.sp)
            }
            if (!st.enabled) AccentButton("Включить эквалайзер", { EqRuntime.setEnabled(true) }, Modifier.fillMaxWidth())
        }

        KCard(title = "10 полос", trailing = { Text("±15 дБ", color = KColors.Muted, fontSize = 12.sp) }) {
            Row(
                Modifier
                    .fillMaxWidth()
                    .height(230.dp),
                horizontalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                s.bands.forEachIndexed { i, db ->
                    EqFader(
                        value = db,
                        label = EqSettings.BAND_LABELS.getOrElse(i) { "" },
                        range = 15f,
                        onChange = { v -> EqRuntime.updateSettings { it.withBand(i, v) } },
                        modifier = Modifier
                            .weight(1f)
                            .fillMaxHeight(),
                        dim = !st.enabled,
                    )
                }
            }
            Text("Тяните полосу вверх/вниз, двойной тап — 0 дБ. Саб-бас — 31–62, «удар» бочки — 125, голос — 1–4k, «воздух» — 8–16k.", color = KColors.Muted, fontSize = 12.sp)
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                SecondaryButton("Сброс тона", onClick = EqRuntime::resetTone)
            }
        }

        KCard(title = "Бас и верха") {
            LabeledSlider("Бас-буст", fmtDb(s.bassDb), s.bassDb, 0f..15f, 0.5f, { v -> EqRuntime.updateSettings { it.copy(bassDb = v) } }, "Мягкий шельф: поднимает весь низ ниже частоты, как сабвуфер")
            LabeledSlider("Частота баса", "${s.bassHz.roundToInt()} Гц", s.bassHz, 30f..300f, 5f, { v -> EqRuntime.updateSettings { it.copy(bassHz = v) } }, enabled = s.bassDb > 0f)
            LabeledSlider("Верха", fmtDb(s.trebleDb), s.trebleDb, -12f..12f, 0.5f, { v -> EqRuntime.updateSettings { it.copy(trebleDb = v) } }, "Детали и воздух; в минус — если наушники «режут» слух")
            LabeledSlider("Частота верхов", "${String.format(java.util.Locale.US, "%.1f", s.trebleHz / 1000f)} кГц", s.trebleHz, 2000f..14000f, 250f, { v -> EqRuntime.updateSettings { it.copy(trebleHz = v) } }, enabled = s.trebleDb != 0f)
        }

        KCard(title = "Громкость и защита") {
            LabeledSlider(
                "Предусиление", fmtDb(s.preampDb), s.preampDb, -15f..12f, 0.5f, { v -> EqRuntime.updateSettings { it.copy(preampDb = v) } },
                "В плюс — громче системного максимума (тихие наушники, тихие треки). Лимитер не даст захрипеть.",
            )
            SwitchRow("Авто-запас (антиклип)", s.autoHeadroom, { v -> EqRuntime.updateSettings { it.copy(autoHeadroom = v) } }, "Опускает уровень на пик подъёма — буст баса не искажается. Громкость верните кнопками или предусилением")
            SwitchRow("Защитный лимитер", s.limiter, { v -> EqRuntime.updateSettings { it.copy(limiter = v) } }, "Быстрый лимитер на −0.5 дБFS: никакого цифрового клипа")
            val bal = s.balance
            val balText = when {
                abs(bal) < 0.01f -> "центр"
                bal > 0 -> "правее ${(bal * 100).roundToInt()}%"
                else -> "левее ${(-bal * 100).roundToInt()}%"
            }
            LabeledSlider("Баланс Л/П", balText, bal, -1f..1f, 0.02f, { v -> EqRuntime.updateSettings { it.copy(balance = v) } }, "Если один наушник играет тише или хуже слышит одно ухо")
        }
        Spacer(Modifier.height(8.dp))
    }
}
