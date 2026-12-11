package com.katya.cast.ui.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.katya.cast.ui.MainViewModel
import com.katya.cast.ui.components.AccentButton
import com.katya.cast.ui.components.DangerButton
import com.katya.cast.ui.components.KCard
import com.katya.cast.ui.components.SecondaryButton
import com.katya.cast.ui.components.WarningBanner
import com.katya.cast.ui.components.kFieldColors
import com.katya.cast.ui.theme.KColors

@Composable
fun DialogTab(vm: MainViewModel) {
    val eng by vm.engine.collectAsStateWithLifecycle()
    val askBusy by vm.askBusy.collectAsStateWithLifecycle()
    val askReply by vm.askReply.collectAsStateWithLifecycle()
    val sayBusy by vm.sayBusy.collectAsStateWithLifecycle()
    val sayResult by vm.sayResult.collectAsStateWithLifecycle()
    var query by rememberSaveable { mutableStateOf("") }
    var text by rememberSaveable { mutableStateOf("") }
    var whisper by rememberSaveable { mutableStateOf(false) }
    val online = eng.ip.isNotEmpty()

    Column(
        Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp, vertical = 14.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        if (!eng.connected) WarningBanner("Станция не подключена — сначала найдите её на вкладке «Пульт».")

        KCard(title = "Спросить Катю") {
            OutlinedTextField(
                value = query,
                onValueChange = { query = it },
                placeholder = { Text("Например: какая погода завтра?") },
                minLines = 2,
                maxLines = 5,
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
                keyboardActions = KeyboardActions(onSend = {
                    vm.ask(query)
                    query = ""
                }),
                colors = kFieldColors(),
                modifier = Modifier.fillMaxWidth(),
            )
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                AccentButton(
                    if (askBusy) "Думает…" else "Спросить",
                    onClick = {
                        vm.ask(query)
                        query = ""
                    },
                    enabled = online && query.isNotBlank(),
                    busy = askBusy,
                )
                Text("LLM + MCP-поиск + озвучка на Станции, до 45 с", color = KColors.Muted, fontSize = 12.sp, modifier = Modifier.weight(1f))
            }
            if (askReply.isNotEmpty()) {
                SelectionContainer {
                    Text(
                        askReply,
                        color = if (askReply.startsWith("⚠")) KColors.Danger else KColors.Text,
                        fontSize = 15.sp,
                        modifier = Modifier
                            .fillMaxWidth()
                            .clip(RoundedCornerShape(10.dp))
                            .background(KColors.Field)
                            .border(1.dp, KColors.Border, RoundedCornerShape(10.dp))
                            .padding(12.dp),
                    )
                }
            }
        }

        KCard(title = "Сказать голосом (TTS)") {
            OutlinedTextField(
                value = text,
                onValueChange = { text = it },
                placeholder = { Text("Любая фраза для колонки…") },
                minLines = 2,
                maxLines = 5,
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
                keyboardActions = KeyboardActions(onSend = {
                    vm.say(text, whisper)
                    text = ""
                }),
                colors = kFieldColors(),
                modifier = Modifier.fillMaxWidth(),
            )
            Row(verticalAlignment = Alignment.CenterVertically) {
                Checkbox(
                    checked = whisper,
                    onCheckedChange = { whisper = it },
                    colors = CheckboxDefaults.colors(checkedColor = KColors.Accent, uncheckedColor = KColors.Muted, checkmarkColor = KColors.OnAccent),
                )
                Text("Шёпотом", color = KColors.Text, modifier = Modifier.weight(1f))
                SecondaryButton(
                    if (sayBusy) "Озвучиваю…" else "Сказать",
                    onClick = {
                        vm.say(text, whisper)
                        text = ""
                    },
                    enabled = online && text.isNotBlank() && !sayBusy,
                )
            }
            if (sayResult.isNotEmpty()) {
                Text(sayResult, color = if (sayResult.startsWith("⚠")) KColors.Danger else KColors.Accent, fontSize = 13.sp)
            }
        }

        KCard(title = "Быстрые действия") {
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                DangerButton("Стоп речь", onClick = vm::stopSpeech, modifier = Modifier.weight(1f), enabled = online)
                SecondaryButton("Новый диалог", onClick = vm::newDialog, modifier = Modifier.weight(1f), enabled = online)
            }
            Text("«Стоп» прерывает речь Кати и Алисы; «Новый диалог» очищает контекст LLM.", color = KColors.Muted, fontSize = 12.sp)
        }
    }
}
