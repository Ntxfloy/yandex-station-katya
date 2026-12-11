package com.katya.cast.ui.screens

import android.os.Build
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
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
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.katya.cast.core.ConnState
import com.katya.cast.core.EngineState
import com.katya.cast.core.Metrics
import com.katya.cast.core.StationStatus
import com.katya.cast.net.WifiState
import com.katya.cast.service.StreamSource
import com.katya.cast.service.StreamState
import com.katya.cast.ui.MainViewModel
import com.katya.cast.ui.components.AccentButton
import com.katya.cast.ui.components.DangerButton
import com.katya.cast.ui.components.KCard
import com.katya.cast.ui.components.Pill
import com.katya.cast.ui.components.SecondaryButton
import com.katya.cast.ui.components.StatChip
import com.katya.cast.ui.components.StatusDot
import com.katya.cast.ui.components.SwitchRow
import com.katya.cast.ui.components.VuMeter
import com.katya.cast.ui.components.WarningBanner
import com.katya.cast.ui.components.kFieldColors
import com.katya.cast.ui.components.kSliderColors
import com.katya.cast.ui.theme.KColors
import java.util.Locale
import kotlin.math.roundToInt

@Composable
fun ControlTab(vm: MainViewModel, onStart: (StreamSource) -> Unit, onStop: () -> Unit) {
    val eng by vm.engine.collectAsStateWithLifecycle()
    val m by vm.metrics.collectAsStateWithLifecycle()
    val wifi by vm.wifi.collectAsStateWithLifecycle()
    val stream by vm.stream.collectAsStateWithLifecycle()
    val gain by vm.gain.collectAsStateWithLifecycle()
    val auto by vm.autoGain.collectAsStateWithLifecycle()
    val source by vm.source.collectAsStateWithLifecycle()
    val volume by vm.volume.collectAsStateWithLifecycle()
    val discovering by vm.discovering.collectAsStateWithLifecycle()
    val mediaZero by vm.mediaVolumeZero.collectAsStateWithLifecycle()
    var showIp by rememberSaveable { mutableStateOf(false) }

    Column(
        Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp, vertical = 14.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Header(eng)
        ConnectionCard(eng, wifi, discovering, onFind = vm::discover, onManual = { showIp = true })
        StreamCard(
            eng = eng, m = m, stream = stream, source = source, gain = gain, auto = auto, mediaZero = mediaZero,
            onSource = vm::setSource, onStart = { onStart(source) }, onStop = onStop,
            onTone = vm::testTone, onGain = vm::setGain, onAuto = vm::setAutoGain,
        )
        VolumeCard(volume, enabled = eng.ip.isNotEmpty(), onChange = vm::onVolumeChange, onStep = vm::stepVolume)
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            DangerButton("Стоп речь", onClick = vm::stopSpeech, modifier = Modifier.weight(1f), enabled = eng.ip.isNotEmpty())
            SecondaryButton("Новый диалог", onClick = vm::newDialog, modifier = Modifier.weight(1f), enabled = eng.ip.isNotEmpty())
        }
        Telemetry(eng.status, wifi)
        Spacer(Modifier.height(8.dp))
    }

    if (showIp) {
        ManualIpDialog(
            initialIp = eng.ip.ifEmpty { vm.lastSavedIp },
            initialHttp = eng.httpPort,
            initialUdp = eng.udpPort,
            onDismiss = { showIp = false },
            onApply = { ip, h, u ->
                showIp = false
                vm.applyManualTarget(ip, h, u)
            },
        )
    }
}

@Composable
private fun Header(eng: EngineState) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        StatusDot(if (eng.connected) KColors.Accent else KColors.Muted)
        Text("Катя Cast & Control", color = KColors.Text, fontSize = 19.sp, fontWeight = FontWeight.Bold)
        val ver = eng.status?.version.orEmpty()
        if (ver.isNotEmpty()) Pill(ver, KColors.Accent)
    }
}

@Composable
private fun ConnectionCard(eng: EngineState, wifi: WifiState, discovering: Boolean, onFind: () -> Unit, onManual: () -> Unit) {
    val scanning = discovering || eng.scanning
    val color = when {
        eng.connected -> KColors.Accent
        scanning || eng.conn == ConnState.SEARCHING -> KColors.Warn
        else -> KColors.Danger
    }
    val title = when {
        eng.connected -> "Станция ${eng.ip}"
        scanning -> "Ищу Станцию…"
        eng.conn == ConnState.SEARCHING -> "Проверяю ${eng.ip.ifEmpty { "адрес" }}…"
        eng.conn == ConnState.NO_NETWORK -> "Нет локальной сети"
        eng.conn == ConnState.LOST && eng.ip.isNotEmpty() -> "Нет связи с ${eng.ip}"
        else -> "Станция не выбрана"
    }
    val sub = when {
        eng.connected -> buildString {
            append("HTTP :${eng.httpPort} · UDP :${eng.udpPort}")
            eng.status?.time?.takeIf { it.isNotEmpty() }?.let { append(" · $it") }
        }
        eng.lastError.isNotEmpty() -> eng.lastError
        else -> "Нажмите «Найти Станцию» — турбо-скан сети за 1–2 с"
    }
    KCard {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            StatusDot(color, 12.dp)
            Column(Modifier.weight(1f)) {
                Text(title, color = KColors.Text, fontSize = 16.sp, fontWeight = FontWeight.Bold)
                Text(sub, color = KColors.Muted, fontSize = 12.sp, maxLines = 2)
            }
        }
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            AccentButton(if (scanning) "Ищу…" else "Найти Станцию", onClick = onFind, modifier = Modifier.weight(1f), busy = scanning)
            SecondaryButton("IP вручную", onClick = onManual)
        }
        val net = when {
            wifi.connected -> "Wi-Fi: ${wifi.ip}/${wifi.prefix}"
            wifi.extraInterfaces.isNotEmpty() -> "Локальная сеть: ${wifi.extraInterfaces.joinToString()}"
            else -> ""
        }
        if (net.isNotEmpty()) Text(net, color = KColors.Muted, fontSize = 12.sp)
        if (!wifi.hasAnyLan) {
            WarningBanner("Телефон не подключён к Wi-Fi. Станция доступна только в локальной сети.")
        }
        if (wifi.vpnActive) {
            WarningBanner("Активен VPN: локальная сеть может быть недоступна. Отключите VPN или разрешите в нём «локальную сеть».")
        }
    }
}

@Composable
private fun StreamCard(
    eng: EngineState,
    m: Metrics,
    stream: StreamState,
    source: StreamSource,
    gain: Float,
    auto: Boolean,
    mediaZero: Boolean,
    onSource: (StreamSource) -> Unit,
    onStart: () -> Unit,
    onStop: () -> Unit,
    onTone: () -> Unit,
    onGain: (Float) -> Unit,
    onAuto: (Boolean) -> Unit,
) {
    val running = stream.running
    val pill = when {
        m.tone -> "ТЕСТ" to KColors.Violet
        running && m.silent -> "ТИШИНА" to KColors.Warn
        running -> "LIVE" to KColors.Accent
        stream.starting -> "ЗАПУСК" to KColors.Warn
        else -> "ОЖИДАНИЕ" to KColors.Muted
    }
    KCard(title = "Звук на Станцию", trailing = { Pill(pill.first, pill.second) }) {
        val systemSupported = Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            SourceChip("Системный звук", source == StreamSource.SYSTEM, enabled = !running && systemSupported, Modifier.weight(1f)) { onSource(StreamSource.SYSTEM) }
            SourceChip("Рация (микрофон)", source == StreamSource.MIC, enabled = !running, Modifier.weight(1f)) { onSource(StreamSource.MIC) }
        }
        if (!systemSupported) {
            Text("Захват системного звука доступен с Android 10. На этом устройстве работает режим «Рация».", color = KColors.Muted, fontSize = 12.sp)
        }

        val big = Modifier
            .fillMaxWidth()
            .height(56.dp)
        if (running || stream.starting) {
            Button(
                onClick = onStop,
                modifier = big,
                shape = RoundedCornerShape(12.dp),
                border = BorderStroke(1.dp, KColors.Danger.copy(alpha = 0.4f)),
                colors = ButtonDefaults.buttonColors(containerColor = KColors.DangerBg, contentColor = KColors.Danger),
            ) { Text("Остановить", fontSize = 17.sp, fontWeight = FontWeight.Bold) }
        } else {
            Button(
                onClick = onStart,
                modifier = big,
                shape = RoundedCornerShape(12.dp),
                colors = ButtonDefaults.buttonColors(containerColor = KColors.Accent, contentColor = KColors.OnAccent),
            ) { Text("Передать звук на Станцию", fontSize = 17.sp, fontWeight = FontWeight.Bold) }
        }

        VuMeter(if (running || m.tone) m.outPeak else 0f)
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            Text("пакетов ${m.packetsSent}" + if (m.dropped > 0) " · потеряно ${m.dropped}" else "", color = KColors.Muted, fontSize = 12.sp)
            Text("вход ${fmtDb(m.inPeak)} · ×${String.format(Locale.US, "%.2f", m.gain)}", color = KColors.Muted, fontSize = 12.sp)
        }
        if (stream.info.isNotEmpty() && running) Text(stream.info, color = KColors.Muted, fontSize = 12.sp)
        if (running && m.silent) {
            val hint = when {
                mediaZero -> "Тишина: громкость медиа на телефоне = 0. Прибавьте громкость музыки."
                source == StreamSource.SYSTEM -> "Приходит тишина. Включите воспроизведение; если музыка играет — приложение-источник запрещает захват (allowAudioPlaybackCapture=false). Станция закроет плеер, стрим возобновится сам."
                else -> "Тишина в микрофоне — отправка на паузе, говорите."
            }
            WarningBanner(hint)
        }
        if (running && !eng.connected && eng.ip.isEmpty()) {
            WarningBanner("Станция ещё не найдена — звук пойдёт, как только автопоиск её обнаружит.")
        }
        stream.error?.takeIf { it.isNotEmpty() && !running }?.let { WarningBanner(it, KColors.Danger) }

        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            SecondaryButton(if (m.tone) "Играет…" else "Тест звука", onClick = onTone, enabled = eng.ip.isNotEmpty() && !m.tone)
            Text("Аккорд A-dur 0.6 с: проверка связи и динамика", color = KColors.Muted, fontSize = 12.sp, modifier = Modifier.weight(1f))
        }

        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            Text("Усиление", color = if (auto) KColors.Muted else KColors.Text, fontSize = 14.sp, fontWeight = FontWeight.Medium)
            Text(if (auto) "авто" else "×${String.format(Locale.US, "%.1f", gain)}", color = KColors.Accent, fontWeight = FontWeight.Bold)
        }
        var local by remember(gain) { mutableFloatStateOf(gain) }
        Slider(
            value = local,
            onValueChange = { local = (it * 10f).roundToInt() / 10f },
            onValueChangeFinished = { onGain(local) },
            valueRange = 0.5f..3.0f,
            steps = 24,
            enabled = !auto,
            colors = kSliderColors(),
        )
        SwitchRow(
            label = "RMS Автоуровень",
            sub = "Медленный broadcast-нормалайзер для тихих источников (не «качает» на басах)",
            checked = auto,
            onChange = onAuto,
        )
    }
}

private fun fmtDb(p: Float): String =
    if (p <= 0.00001f) "−∞ дБ" else String.format(Locale.US, "%.0f дБ", 20f * kotlin.math.log10(p))

@Composable
private fun SourceChip(text: String, selected: Boolean, enabled: Boolean, modifier: Modifier, onClick: () -> Unit) {
    Button(
        onClick = onClick,
        enabled = enabled,
        modifier = modifier,
        shape = RoundedCornerShape(9.dp),
        border = BorderStroke(1.dp, if (selected) KColors.Accent else KColors.Border),
        colors = ButtonDefaults.buttonColors(
            containerColor = if (selected) KColors.AccentBg else KColors.Field,
            contentColor = if (selected) KColors.Accent else KColors.Text,
            disabledContainerColor = if (selected) KColors.AccentBg else KColors.Field,
            disabledContentColor = if (selected) KColors.Accent.copy(alpha = 0.7f) else KColors.Muted,
        ),
    ) { Text(text, fontSize = 13.sp, fontWeight = FontWeight.SemiBold, maxLines = 1) }
}

@Composable
private fun VolumeCard(volume: Int, enabled: Boolean, onChange: (Int) -> Unit, onStep: (Int) -> Unit) {
    KCard(title = "Громкость Станции", trailing = {
        Text(if (volume >= 0) "$volume%" else "--%", color = KColors.Accent, fontSize = 16.sp, fontWeight = FontWeight.Bold)
    }) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            SecondaryButton("−10%", onClick = { onStep(-10) }, enabled = enabled)
            Slider(
                value = volume.coerceAtLeast(0).toFloat(),
                onValueChange = { onChange(it.roundToInt()) },
                valueRange = 0f..100f,
                steps = 19,
                enabled = enabled,
                colors = kSliderColors(),
                modifier = Modifier.weight(1f),
            )
            SecondaryButton("+10%", onClick = { onStep(10) }, enabled = enabled)
        }
    }
}

@Composable
private fun Telemetry(st: StationStatus?, wifi: WifiState) {
    KCard(title = "Телеметрия Станции") {
        if (st == null) {
            Text("Нет данных — Станция не отвечает", color = KColors.Muted, fontSize = 13.sp)
            return@KCard
        }
        val pc = st.pcAudio
        val pcState = when {
            pc.active && pc.ducking -> "Приглушён"
            pc.active -> "Играет"
            else -> "Ожидание (${pc.packets})"
        }
        val sender = when {
            pc.sender.isEmpty() -> "—"
            pc.sender == wifi.ip -> "${pc.sender} (этот телефон)"
            else -> pc.sender
        }
        val chips = listOf(
            Triple("Алиса", st.aliceState, if (st.aliceState == "IDLE") KColors.Text else KColors.Violet),
            Triple("VQE AEC", if (st.vqeAec) "Активен · rms ${st.vqeRms}" else "Выкл", if (st.vqeAec) KColors.Accent else KColors.Warn),
            Triple("Микрофон / гейн", if (st.micMuted) "МЬЮТ" else "Вкл · ${String.format(Locale.US, "%.0f", st.vqeGain)}x", if (st.micMuted) KColors.Danger else KColors.Text),
            Triple("Модель", st.model, KColors.Text),
            Triple("MCP поиск", if (st.mcpTools > 0) "${st.mcpTools} инстр." else "Выкл", if (st.mcpTools > 0) KColors.Accent else KColors.Muted),
            Triple("RAM / Swap", "${st.memAvailMb} / ${st.swapFreeMb} МБ", if (st.memAvailMb in 1..24) KColors.Warn else KColors.Text),
            Triple("Поток :${if (pc.port > 0) pc.port else 17788}", pcState, if (pc.active) KColors.Accent else KColors.Text),
            Triple("Кто стримит", sender, KColors.Text),
            Triple("Голос", st.voice, KColors.Text),
            Triple("Факты памяти", st.factsCount.toString(), KColors.Text),
        )
        chips.chunked(2).forEach { row ->
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                row.forEach { (k, v, c) -> StatChip(k, v, Modifier.weight(1f), c) }
                if (row.size == 1) Spacer(Modifier.weight(1f))
            }
        }
    }
}

@Composable
private fun ManualIpDialog(initialIp: String, initialHttp: Int, initialUdp: Int, onDismiss: () -> Unit, onApply: (String, Int, Int) -> Unit) {
    var ip by rememberSaveable { mutableStateOf(initialIp) }
    var http by rememberSaveable { mutableStateOf(initialHttp.toString()) }
    var udp by rememberSaveable { mutableStateOf(initialUdp.toString()) }
    val ipOk = Regex("^((25[0-5]|2[0-4]\\d|1?\\d?\\d)\\.){3}(25[0-5]|2[0-4]\\d|1?\\d?\\d)$").matches(ip.trim())
    val httpP = http.toIntOrNull()?.takeIf { it in 1..65535 }
    val udpP = udp.toIntOrNull()?.takeIf { it in 1..65535 }
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = KColors.Surface,
        titleContentColor = KColors.Text,
        textContentColor = KColors.Text,
        title = { Text("Адрес Станции", fontWeight = FontWeight.Bold) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                OutlinedTextField(
                    value = ip, onValueChange = { ip = it.trim() }, singleLine = true,
                    label = { Text("IP (например 192.168.0.4)") },
                    isError = ip.isNotEmpty() && !ipOk,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri),
                    colors = kFieldColors(), modifier = Modifier.fillMaxWidth(),
                )
                Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    OutlinedTextField(
                        value = http, onValueChange = { http = it.filter(Char::isDigit).take(5) }, singleLine = true,
                        label = { Text("HTTP API") }, isError = httpP == null,
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                        colors = kFieldColors(), modifier = Modifier.weight(1f),
                    )
                    OutlinedTextField(
                        value = udp, onValueChange = { udp = it.filter(Char::isDigit).take(5) }, singleLine = true,
                        label = { Text("UDP звук") }, isError = udpP == null,
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                        colors = kFieldColors(), modifier = Modifier.weight(1f),
                    )
                }
                Text("По умолчанию Катя: API :8088, звук UDP :17788", color = KColors.Muted, fontSize = 12.sp)
            }
        },
        confirmButton = {
            TextButton(onClick = { onApply(ip.trim(), httpP ?: 8088, udpP ?: 17788) }, enabled = ipOk && httpP != null && udpP != null) {
                Text("Подключить", color = if (ipOk) KColors.Accent else KColors.Muted, fontWeight = FontWeight.Bold)
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("Отмена", color = KColors.Muted) }
        },
    )
}
