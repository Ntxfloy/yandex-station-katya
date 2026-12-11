package com.katya.eq.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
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
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.katya.eq.EqRuntime
import com.katya.eq.core.Profile

private fun deviceName(key: String): String = when {
    key == "speaker" -> "Динамик"
    key == "wired" -> "Проводные"
    key.contains(':') -> key.substringAfter(':')
    else -> key
}

@Composable
fun PresetsScreen() {
    val st by EqRuntime.state.collectAsStateWithLifecycle()
    var rename by rememberSaveable { mutableStateOf<String?>(null) }
    val active = st.activePreset

    Column(
        Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp, vertical = 14.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Text("Пресеты", color = KColors.Text, fontSize = 22.sp, fontWeight = FontWeight.Bold)

        KCard(title = "Звучание", trailing = { Text(active?.name ?: "Свой", color = KColors.Accent, fontSize = 13.sp, fontWeight = FontWeight.Bold) }) {
            Text("Меняют только тональность. Коррекция AutoEq, баланс и громкость профиля «${st.active.name}» остаются.", color = KColors.Muted, fontSize = 12.sp)
            if (st.presets.isEmpty()) Text("Загружаю…", color = KColors.Muted, fontSize = 13.sp)
            st.presets.chunked(3).forEach { row ->
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    row.forEach { p -> ChoiceChip(p.name, p.id == active?.id, Modifier.weight(1f)) { EqRuntime.applyPreset(p) } }
                    repeat(3 - row.size) { Spacer(Modifier.weight(1f)) }
                }
            }
            active?.hint?.takeIf { it.isNotEmpty() }?.let { Text(it, color = KColors.Muted, fontSize = 12.sp) }
        }

        KCard(title = "Профили") {
            Text("Профиль = настройки + AutoEq. Привязанный к наушникам профиль включается сам, когда они подключаются.", color = KColors.Muted, fontSize = 12.sp)
            st.profiles.forEach { p ->
                ProfileRow(
                    p = p,
                    isActive = p.id == st.activeId,
                    isDefault = p.id == st.defaultId,
                    devices = st.deviceMap.filterValues { it == p.id }.keys.map(::deviceName),
                    canDelete = st.profiles.size > 1,
                    onSelect = { EqRuntime.selectProfile(p.id) },
                    onDefault = { EqRuntime.setDefaultProfile(p.id) },
                    onRename = { rename = p.id },
                    onDelete = { EqRuntime.deleteProfile(p.id) },
                )
            }
        }
        Spacer(Modifier.height(8.dp))
    }

    val renameId = rename
    if (renameId != null) {
        val p = st.profiles.firstOrNull { it.id == renameId }
        if (p == null) {
            rename = null
        } else {
            NameDialog(title = "Переименовать", hint = "Например: «AirPods — бас»", initial = p.name, onDismiss = { rename = null }) {
                rename = null
                EqRuntime.renameProfile(p.id, it)
            }
        }
    }
}

@Composable
private fun ProfileRow(
    p: Profile,
    isActive: Boolean,
    isDefault: Boolean,
    devices: List<String>,
    canDelete: Boolean,
    onSelect: () -> Unit,
    onDefault: () -> Unit,
    onRename: () -> Unit,
    onDelete: () -> Unit,
) {
    val shape = RoundedCornerShape(10.dp)
    Column(
        Modifier
            .fillMaxWidth()
            .clip(shape)
            .background(if (isActive) KColors.AccentBg else KColors.Field)
            .border(1.dp, if (isActive) KColors.Accent else KColors.Border, shape)
            .padding(horizontal = 12.dp, vertical = 8.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(p.name, color = KColors.Text, fontSize = 15.sp, fontWeight = FontWeight.Bold, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
            if (isActive) Pill("ИГРАЕТ", KColors.Accent)
            if (isDefault) Pill("ПО УМОЛЧ.", KColors.Violet)
        }
        val sub = buildList {
            if (devices.isNotEmpty()) add("устройства: " + devices.joinToString())
            p.autoEq?.let { add("AutoEq: ${it.name}") }
        }.joinToString(" · ")
        if (sub.isNotEmpty()) Text(sub, color = KColors.Muted, fontSize = 12.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
        Row {
            if (!isActive) TextButton(onClick = onSelect) { Text("Выбрать", color = KColors.Accent, fontSize = 12.sp) }
            if (!isDefault) TextButton(onClick = onDefault) { Text("По умолчанию", color = KColors.Text, fontSize = 12.sp) }
            TextButton(onClick = onRename) { Text("Имя", color = KColors.Text, fontSize = 12.sp) }
            if (canDelete) TextButton(onClick = onDelete) { Text("Удалить", color = KColors.Danger, fontSize = 12.sp) }
        }
    }
}
