package com.katya.eq.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.katya.eq.EqRuntime
import com.katya.eq.core.AutoEqProfile
import com.katya.eq.core.EqCore
import com.katya.eq.core.IndexEntry
import com.katya.eq.net.AutoEqClient
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File
import kotlin.math.roundToInt

@Composable
fun HeadphonesScreen() {
    val st by EqRuntime.state.collectAsStateWithLifecycle()
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    var query by rememberSaveable { mutableStateOf("") }
    var results by remember { mutableStateOf<List<IndexEntry>>(emptyList()) }
    var indexCount by remember { mutableIntStateOf(0) }
    var loadingIndex by remember { mutableStateOf(false) }
    var fetching by remember { mutableStateOf<String?>(null) }
    var pasteDialog by rememberSaveable { mutableStateOf(false) }
    var newProfileDialog by rememberSaveable { mutableStateOf(false) }
    val profile = st.active

    fun loadIndex(force: Boolean) {
        if (loadingIndex) return
        scope.launch {
            loadingIndex = true
            AutoEqClient.ensureIndex(ctx, force)
                .onSuccess {
                    indexCount = it
                    if (force) EqRuntime.toast("База AutoEq обновлена: $it профилей")
                }
                .onFailure { EqRuntime.toast(it.message ?: "Не удалось загрузить базу") }
            loadingIndex = false
        }
    }

    fun applyEntry(e: IndexEntry) {
        if (fetching != null) return
        scope.launch {
            fetching = e.url
            AutoEqClient.fetchProfile(e)
                .onSuccess { pts ->
                    val now = EqRuntime.state.value
                    // AutoEq — характеристика конкретных наушников: заводим им свой профиль, если его ещё нет
                    if (!now.boundToDevice && now.device.isHeadphones) EqRuntime.createProfile(e.name)
                    EqRuntime.setAutoEq(AutoEqProfile(e.name, e.label, pts))
                }
                .onFailure { EqRuntime.toast("Не удалось скачать профиль: ${it.message}") }
            fetching = null
        }
    }

    LaunchedEffect(Unit) {
        indexCount = withContext(Dispatchers.Default) { EqCore.indexSize() }
        if (indexCount == 0 && File(ctx.filesDir, "autoeq_index.md").exists()) loadIndex(false)
    }
    LaunchedEffect(query, indexCount) {
        if (indexCount == 0 || query.isBlank()) {
            results = emptyList()
            return@LaunchedEffect
        }
        delay(150)
        results = withContext(Dispatchers.Default) { EqCore.search(query, 40) }
    }

    Column(
        Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp, vertical = 14.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Text("Наушники", color = KColors.Text, fontSize = 22.sp, fontWeight = FontWeight.Bold)

        KCard(title = "Сейчас играет через") {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Pill(st.device.kindLabel, KColors.Violet)
                Text(st.device.label, color = KColors.Text, fontSize = 16.sp, fontWeight = FontWeight.Bold, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            Text(
                if (st.boundToDevice) "Профиль «${profile.name}» привязан к этому устройству — включается сам при подключении."
                else "Своего профиля нет — играет профиль по умолчанию «${profile.name}».",
                color = KColors.Muted,
                fontSize = 12.sp,
            )
            st.profiles.chunked(2).forEach { row ->
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    row.forEach { p ->
                        ChoiceChip(p.name, selected = p.id == st.activeId, modifier = Modifier.weight(1f)) { EqRuntime.selectProfile(p.id) }
                    }
                    if (row.size == 1) Spacer(Modifier.weight(1f))
                }
            }
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                AccentButton("Новый профиль", { newProfileDialog = true }, Modifier.weight(1f))
                if (st.boundToDevice) SecondaryButton("Отвязать", EqRuntime::unbindDevice)
            }
        }

        KCard(title = "AutoEq · коррекция под модель") {
            Text(
                "Измерения тысяч наушников (oratory1990, crinacle и др.). Коррекция выравнивает АЧХ вашей модели к эталону Harman: чище середина, собранный бас, без «песка» на верхах. Разница слышна сразу.",
                color = KColors.Muted,
                fontSize = 12.sp,
            )
            profile.autoEq?.let { ae ->
                Text("Сейчас: ${ae.name}" + if (ae.source.isNotEmpty()) " · ${ae.source}" else "", color = KColors.Violet, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
                LabeledSlider(
                    "Сила коррекции",
                    "${(profile.settings.autoeqStrength * 100).roundToInt()}%",
                    profile.settings.autoeqStrength,
                    0f..1f,
                    0.05f,
                    { v -> EqRuntime.updateSettings { it.copy(autoeqStrength = v) } },
                    "100% — точно к эталону; меньше — сохранить часть «фирменного» звука",
                )
                DangerButton("Убрать коррекцию", { EqRuntime.setAutoEq(null) }, Modifier.fillMaxWidth())
            }
            if (indexCount == 0) {
                AccentButton(if (loadingIndex) "Загружаю базу…" else "Загрузить базу AutoEq (~1 МБ)", { loadIndex(false) }, Modifier.fillMaxWidth(), busy = loadingIndex)
            } else {
                OutlinedTextField(
                    value = query,
                    onValueChange = { query = it.take(60) },
                    singleLine = true,
                    label = { Text("Модель: AirPods Pro, WH-1000XM4, HD 600…") },
                    colors = kFieldColors(),
                    modifier = Modifier.fillMaxWidth(),
                )
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
                    Text("В базе $indexCount профилей", color = KColors.Muted, fontSize = 12.sp)
                    TextButton(onClick = { loadIndex(true) }, enabled = !loadingIndex) { Text(if (loadingIndex) "Обновляю…" else "Обновить", color = KColors.Accent, fontSize = 12.sp) }
                }
                results.forEach { e -> ResultRow(e, busy = fetching == e.url) { applyEntry(e) } }
                if (query.isNotBlank() && results.isEmpty()) {
                    Text("Ничего не нашлось. Попробуйте короче: «xm4», «buds2», «hd6».", color = KColors.Muted, fontSize = 12.sp)
                }
            }
            SecondaryButton("Вставить профиль вручную", { pasteDialog = true }, Modifier.fillMaxWidth())
        }

        KCard(title = "Режим работы") {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                ChoiceChip("Весь звук", st.mode == EqRuntime.MODE_GLOBAL, Modifier.weight(1f)) { EqRuntime.setMode(EqRuntime.MODE_GLOBAL) }
                ChoiceChip("По приложениям", st.mode == EqRuntime.MODE_SESSIONS, Modifier.weight(1f)) { EqRuntime.setMode(EqRuntime.MODE_SESSIONS) }
            }
            Text(
                if (st.mode == EqRuntime.MODE_GLOBAL) "Эффект на общем миксе: музыка, YouTube, игры, браузер — всё. Если на вашей прошивке эффекта не слышно, включите «По приложениям»."
                else "Эффект цепляется к плеерам, которые сами сообщают сессию (Spotify, Яндекс Музыка, VLC, Poweramp…). Сейчас сессий: ${st.sessions.size}" +
                    st.sessions.values.filter { it.isNotEmpty() }.distinct().joinToString(prefix = " (", postfix = ")").takeIf { st.sessions.values.any { it.isNotEmpty() } }.orEmpty(),
                color = KColors.Muted,
                fontSize = 12.sp,
            )
        }
        Spacer(Modifier.height(8.dp))
    }

    if (newProfileDialog) {
        NameDialog(
            title = "Новый профиль",
            hint = "Скопирует текущие настройки и привяжется к «${st.device.label}»",
            initial = st.device.label,
            onDismiss = { newProfileDialog = false },
        ) {
            newProfileDialog = false
            EqRuntime.createProfile(it)
        }
    }
    if (pasteDialog) {
        PasteProfileDialog(onDismiss = { pasteDialog = false }) { name, text ->
            EqCore.parseProfile(text)
                .onSuccess { pts ->
                    pasteDialog = false
                    EqRuntime.setAutoEq(AutoEqProfile(name.ifBlank { "Свой профиль" }, "вручную", pts))
                }
                .onFailure { EqRuntime.toast(it.message ?: "Не удалось разобрать профиль") }
        }
    }
}

@Composable
private fun ResultRow(e: IndexEntry, busy: Boolean, onClick: () -> Unit) {
    val shape = RoundedCornerShape(10.dp)
    Row(
        Modifier
            .fillMaxWidth()
            .clip(shape)
            .background(KColors.Field)
            .border(1.dp, KColors.Border, shape)
            .clickable(enabled = !busy, onClick = onClick)
            .padding(horizontal = 12.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text(e.name, color = KColors.Text, fontSize = 14.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(e.label, color = KColors.Muted, fontSize = 11.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        if (busy) CircularProgressIndicator(Modifier.size(18.dp), color = KColors.Accent, strokeWidth = 2.dp)
        else Text("Применить", color = KColors.Accent, fontSize = 12.sp, fontWeight = FontWeight.Bold)
    }
}

@Composable
fun NameDialog(title: String, hint: String, initial: String, onDismiss: () -> Unit, onOk: (String) -> Unit) {
    var name by rememberSaveable { mutableStateOf(initial) }
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = KColors.Surface,
        titleContentColor = KColors.Text,
        textContentColor = KColors.Text,
        title = { Text(title, fontWeight = FontWeight.Bold) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(value = name, onValueChange = { name = it.take(32) }, singleLine = true, label = { Text("Название") }, colors = kFieldColors(), modifier = Modifier.fillMaxWidth())
                Text(hint, color = KColors.Muted, fontSize = 12.sp)
            }
        },
        confirmButton = { TextButton(onClick = { onOk(name) }, enabled = name.isNotBlank()) { Text("Готово", color = KColors.Accent, fontWeight = FontWeight.Bold) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Отмена", color = KColors.Muted) } },
    )
}

@Composable
private fun PasteProfileDialog(onDismiss: () -> Unit, onApply: (String, String) -> Unit) {
    var name by rememberSaveable { mutableStateOf("") }
    var text by rememberSaveable { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = KColors.Surface,
        titleContentColor = KColors.Text,
        textContentColor = KColors.Text,
        title = { Text("Профиль вручную", fontWeight = FontWeight.Bold) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(value = name, onValueChange = { name = it.take(40) }, singleLine = true, label = { Text("Название (необязательно)") }, colors = kFieldColors(), modifier = Modifier.fillMaxWidth())
                OutlinedTextField(
                    value = text,
                    onValueChange = { text = it.take(20_000) },
                    label = { Text("GraphicEQ: … или Filter 1: ON PK Fc …") },
                    colors = kFieldColors(),
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 140.dp, max = 260.dp),
                )
                Text("Подходит экспорт с autoeq.app (Wavelet / Equalizer APO) и файлы AutoEq.", color = KColors.Muted, fontSize = 12.sp)
            }
        },
        confirmButton = { TextButton(onClick = { onApply(name, text) }, enabled = text.isNotBlank()) { Text("Применить", color = KColors.Accent, fontWeight = FontWeight.Bold) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Отмена", color = KColors.Muted) } },
    )
}
