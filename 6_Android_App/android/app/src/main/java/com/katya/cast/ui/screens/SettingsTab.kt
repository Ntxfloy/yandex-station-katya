package com.katya.cast.ui.screens

import android.os.Build
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.katya.cast.BuildConfig
import com.katya.cast.core.Katya
import com.katya.cast.ui.MainViewModel
import com.katya.cast.ui.components.AccentButton
import com.katya.cast.ui.components.DropdownPicker
import com.katya.cast.ui.components.KCard
import com.katya.cast.ui.components.SecondaryButton
import com.katya.cast.ui.components.SwitchRow
import com.katya.cast.ui.components.WarningBanner
import com.katya.cast.ui.components.kFieldColors
import com.katya.cast.ui.theme.KColors

/** Голоса Yandex TTS — тот же список, что в веб-панели Кати. */
private val VOICES = listOf(
    "shitova.gpu" to "shitova.gpu — Алиса студийная",
    "jane" to "jane — Джейн",
    "omazh" to "omazh — Омаж",
    "oksana" to "oksana — Оксана",
    "zahar" to "zahar — Захар (мужской)",
    "ermil" to "ermil — Ермил (мужской)",
    "kostya" to "kostya — Костя (мужской)",
)

@Composable
fun SettingsTab(vm: MainViewModel) {
    val eng by vm.engine.collectAsStateWithLifecycle()
    val draft by vm.draft.collectAsStateWithLifecycle()
    val loaded by vm.settingsLoaded.collectAsStateWithLifecycle()
    val busy by vm.settingsBusy.collectAsStateWithLifecycle()
    val models by vm.models.collectAsStateWithLifecycle()
    val modelsBusy by vm.modelsBusy.collectAsStateWithLifecycle()
    val logs by vm.logs.collectAsStateWithLifecycle()
    val logsAuto by vm.logsAuto.collectAsStateWithLifecycle()
    val clipboard = LocalClipboardManager.current
    val online = eng.ip.isNotEmpty()

    Column(
        Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp, vertical = 14.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        if (!eng.connected) WarningBanner("Станция не подключена — настройки загрузятся после подключения.")

        KCard(title = "Настройки ассистента", trailing = {
            if (busy) CircularProgressIndicator(Modifier.size(18.dp), color = KColors.Accent, strokeWidth = 2.dp)
            else SecondaryButton("Перечитать", onClick = vm::loadSettings, enabled = online)
        }) {
            Label("Модель LLM (живой список /api/models)")
            Row(verticalAlignment = Alignment.CenterVertically) {
                val opts = (if (draft.model.isNotEmpty() && draft.model !in models) models + draft.model else models).map { it to it }
                DropdownPicker(draft.model, opts, onPick = { m -> vm.updateDraft { it.copy(model = m) } }, modifier = Modifier.weight(1f), enabled = online)
                IconButton(onClick = { vm.loadModels(true) }, enabled = online && !modelsBusy) {
                    if (modelsBusy) CircularProgressIndicator(Modifier.size(18.dp), color = KColors.Accent, strokeWidth = 2.dp)
                    else Icon(Icons.Filled.Refresh, contentDescription = "Обновить список моделей", tint = KColors.Accent)
                }
            }
            Label("Голос озвучки")
            val voices = if (VOICES.none { it.first == draft.voice } && draft.voice.isNotEmpty()) VOICES + (draft.voice to draft.voice) else VOICES
            DropdownPicker(draft.voice, voices, onPick = { v -> vm.updateDraft { it.copy(voice = v) } }, enabled = online)
            SwitchRow(
                label = "Авто-шёпот",
                sub = "Если шепнуть Кате — она ответит шёпотом",
                checked = draft.autoWhisper,
                onChange = { on -> vm.updateDraft { it.copy(autoWhisper = on) } },
                enabled = online,
            )
            Label("Системный промпт")
            OutlinedTextField(
                value = draft.prompt,
                onValueChange = { p -> vm.updateDraft { it.copy(prompt = p) } },
                minLines = 4,
                maxLines = 12,
                colors = kFieldColors(),
                modifier = Modifier.fillMaxWidth(),
            )
            Label("MCP-серверы (JSON-массив: name, url, headers)")
            OutlinedTextField(
                value = draft.mcpJson,
                onValueChange = { j -> vm.updateDraft { it.copy(mcpJson = j) } },
                minLines = 3,
                maxLines = 12,
                textStyle = TextStyle(fontFamily = FontFamily.Monospace, fontSize = 12.sp, color = KColors.Text),
                colors = kFieldColors(),
                modifier = Modifier.fillMaxWidth(),
            )
            AccentButton("Сохранить настройки", onClick = vm::saveConfig, enabled = online && loaded, busy = busy)
        }

        KCard(title = "Долговременная память") {
            Label("По одному факту на строку (также можно сказать: «Катя, запомни…»)")
            OutlinedTextField(
                value = draft.memory,
                onValueChange = { t -> vm.updateDraft { it.copy(memory = t) } },
                minLines = 4,
                maxLines = 14,
                colors = kFieldColors(),
                modifier = Modifier.fillMaxWidth(),
            )
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                SecondaryButton("Сохранить память", onClick = vm::saveMemory, enabled = online && loaded)
                val count = draft.memory.lines().count { it.isNotBlank() }
                Text("фактов: $count", color = KColors.Muted, fontSize = 12.sp)
            }
        }

        KCard(title = "Живые логи (/tmp/katya.log)") {
            SwitchRow(label = "Автообновление каждые 2.5 с", checked = logsAuto, onChange = vm::setLogsAuto)
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                SecondaryButton("Обновить", onClick = { vm.refreshLogs(false) }, enabled = online)
                SecondaryButton("Копировать", onClick = {
                    clipboard.setText(AnnotatedString(logs))
                    vm.toast("Логи скопированы")
                }, enabled = logs.isNotEmpty())
            }
            val scroll = rememberScrollState()
            LaunchedEffect(logs) { scroll.scrollTo(scroll.maxValue) }
            Box(
                Modifier
                    .fillMaxWidth()
                    .height(320.dp)
                    .clip(RoundedCornerShape(10.dp))
                    .background(KColors.LogBg)
                    .border(1.dp, KColors.Border, RoundedCornerShape(10.dp))
                    .verticalScroll(scroll)
                    .padding(12.dp),
            ) {
                SelectionContainer {
                    Text(
                        logs.ifEmpty { "Логи появятся после подключения к Станции…" },
                        color = KColors.LogText,
                        fontFamily = FontFamily.Monospace,
                        fontSize = 11.sp,
                        lineHeight = 15.sp,
                    )
                }
            }
        }

        KCard(title = "О приложении") {
            val core = Katya.initError ?: "Rust-ядро libkatya_core.so загружено"
            Info("Версия", "${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE})")
            Info("Ядро", core)
            Info("ABI", Build.SUPPORTED_ABIS.firstOrNull().orEmpty())
            Info("Android", "${Build.VERSION.RELEASE} (API ${Build.VERSION.SDK_INT})")
            Info("Станция", if (eng.ip.isEmpty()) "—" else "${eng.ip} · HTTP :${eng.httpPort} · UDP :${eng.udpPort}")
            if (eng.lastScanMs > 0) Info("Последний скан", "${eng.lastScanMs} мс")
            if (eng.interfaces.isNotEmpty()) Info("Интерфейсы", eng.interfaces.joinToString())
        }
    }
}

@Composable
private fun Label(text: String) {
    Text(text, color = KColors.Muted, fontSize = 12.sp, fontWeight = FontWeight.Medium)
}

@Composable
private fun Info(k: String, v: String) {
    Row(Modifier.fillMaxWidth()) {
        Text(k, color = KColors.Muted, fontSize = 13.sp, modifier = Modifier.weight(0.35f))
        Text(v, color = KColors.Text, fontSize = 13.sp, modifier = Modifier.weight(0.65f))
    }
}
