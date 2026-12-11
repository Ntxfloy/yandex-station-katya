package com.katya.cast.ui

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Home
import androidx.compose.material.icons.filled.Send
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.Icon
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationBarItemDefaults
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Snackbar
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.path
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.katya.cast.core.Katya
import com.katya.cast.service.StreamSource
import com.katya.cast.ui.components.WarningBanner
import com.katya.cast.ui.screens.ControlTab
import com.katya.cast.ui.screens.DialogTab
import com.katya.cast.ui.screens.EqTab
import com.katya.cast.ui.screens.SettingsTab
import com.katya.cast.ui.theme.KColors
import kotlinx.coroutines.flow.merge

private const val TAB_CONTROL = 0
private const val TAB_EQ = 1
private const val TAB_DIALOG = 2
private const val TAB_SETTINGS = 3

/** Иконка эквалайзера (в material-icons-core её нет): три фейдера с ручками. */
private val EqIcon: ImageVector by lazy {
    ImageVector.Builder(name = "Equalizer", defaultWidth = 24.dp, defaultHeight = 24.dp, viewportWidth = 24f, viewportHeight = 24f)
        .path(fill = SolidColor(Color.Black)) {
            // стойки
            moveTo(5f, 3f); lineTo(7f, 3f); lineTo(7f, 21f); lineTo(5f, 21f); close()
            moveTo(11f, 3f); lineTo(13f, 3f); lineTo(13f, 21f); lineTo(11f, 21f); close()
            moveTo(17f, 3f); lineTo(19f, 3f); lineTo(19f, 21f); lineTo(17f, 21f); close()
            // ручки
            moveTo(3f, 12f); lineTo(9f, 12f); lineTo(9f, 16f); lineTo(3f, 16f); close()
            moveTo(9f, 6f); lineTo(15f, 6f); lineTo(15f, 10f); lineTo(9f, 10f); close()
            moveTo(15f, 14f); lineTo(21f, 14f); lineTo(21f, 18f); lineTo(15f, 18f); close()
        }
        .build()
}

@Suppress("DEPRECATION") // Icons.Filled.Send: AutoMirrored-вариант не входит в material-icons-core
@Composable
fun KatyaRoot(vm: MainViewModel, eqVm: EqViewModel, onStartStream: (StreamSource) -> Unit, onStopStream: () -> Unit) {
    var tab by rememberSaveable { mutableIntStateOf(TAB_CONTROL) }
    val snackbar = remember { SnackbarHostState() }
    LaunchedEffect(Unit) {
        merge(vm.events, eqVm.events).collect { snackbar.showSnackbar(it) }
    }
    LaunchedEffect(tab) { vm.setSettingsTabVisible(tab == TAB_SETTINGS) }

    val tabs: List<Pair<String, ImageVector>> = listOf(
        "Пульт" to Icons.Filled.Home,
        "Эквалайзер" to EqIcon,
        "Диалог" to Icons.Filled.Send,
        "Настройки" to Icons.Filled.Settings,
    )

    Scaffold(
        containerColor = KColors.Bg,
        snackbarHost = {
            SnackbarHost(snackbar) { data ->
                Snackbar(snackbarData = data, containerColor = KColors.Sec, contentColor = KColors.Text, actionColor = KColors.Accent)
            }
        },
        bottomBar = {
            NavigationBar(containerColor = KColors.Surface) {
                tabs.forEachIndexed { i, (label, icon) ->
                    NavigationBarItem(
                        selected = tab == i,
                        onClick = { tab = i },
                        icon = { Icon(icon, contentDescription = label) },
                        label = { Text(label, fontSize = 11.sp, maxLines = 1) },
                        colors = NavigationBarItemDefaults.colors(
                            selectedIconColor = KColors.OnAccent,
                            selectedTextColor = KColors.Accent,
                            indicatorColor = KColors.Accent,
                            unselectedIconColor = KColors.Muted,
                            unselectedTextColor = KColors.Muted,
                        ),
                    )
                }
            }
        },
    ) { pad ->
        Box(
            Modifier
                .padding(pad)
                .fillMaxSize(),
        ) {
            val err = Katya.initError
            if (err != null) {
                WarningBanner(err, KColors.Danger, Modifier.padding(16.dp))
            } else {
                when (tab) {
                    TAB_CONTROL -> ControlTab(vm, onStartStream, onStopStream)
                    TAB_EQ -> EqTab(eqVm, vm)
                    TAB_DIALOG -> DialogTab(vm)
                    else -> SettingsTab(vm)
                }
            }
        }
    }
}
