package com.katya.eq.ui

import android.Manifest
import android.content.pm.PackageManager
import android.graphics.Color
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Star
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
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.path
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import com.katya.eq.EqRuntime

class MainActivity : ComponentActivity() {
    private val notifPermission = registerForActivityResult(ActivityResultContracts.RequestPermission()) { }

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge(
            statusBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
            navigationBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
        )
        super.onCreate(savedInstanceState)
        EqRuntime.init(this)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            notifPermission.launch(Manifest.permission.POST_NOTIFICATIONS)
        }
        setContent { EqTheme { EqRoot() } }
    }

    override fun onResume() {
        super.onResume()
        EqRuntime.refreshDevice()
        EqRuntime.request()
    }

    override fun onStop() {
        EqRuntime.flush()
        super.onStop()
    }
}

/** Иконка эквалайзера (в material-icons-core её нет). */
private val EqIcon: ImageVector by lazy {
    ImageVector.Builder(name = "Equalizer", defaultWidth = 24.dp, defaultHeight = 24.dp, viewportWidth = 24f, viewportHeight = 24f)
        .path(fill = SolidColor(androidx.compose.ui.graphics.Color.Black)) {
            moveTo(5f, 3f); lineTo(7f, 3f); lineTo(7f, 21f); lineTo(5f, 21f); close()
            moveTo(11f, 3f); lineTo(13f, 3f); lineTo(13f, 21f); lineTo(11f, 21f); close()
            moveTo(17f, 3f); lineTo(19f, 3f); lineTo(19f, 21f); lineTo(17f, 21f); close()
            moveTo(3f, 12f); lineTo(9f, 12f); lineTo(9f, 16f); lineTo(3f, 16f); close()
            moveTo(9f, 6f); lineTo(15f, 6f); lineTo(15f, 10f); lineTo(9f, 10f); close()
            moveTo(15f, 14f); lineTo(21f, 14f); lineTo(21f, 18f); lineTo(15f, 18f); close()
        }
        .build()
}

/** Иконка наушников. */
private val HeadphonesIcon: ImageVector by lazy {
    ImageVector.Builder(name = "Headphones", defaultWidth = 24.dp, defaultHeight = 24.dp, viewportWidth = 24f, viewportHeight = 24f)
        .path(fill = SolidColor(androidx.compose.ui.graphics.Color.Black)) {
            // дужка
            moveTo(12f, 3f)
            curveTo(7f, 3f, 3f, 7f, 3f, 12f)
            lineTo(3f, 14f)
            lineTo(5f, 14f)
            lineTo(5f, 12f)
            curveTo(5f, 8.1f, 8.1f, 5f, 12f, 5f)
            curveTo(15.9f, 5f, 19f, 8.1f, 19f, 12f)
            lineTo(19f, 14f)
            lineTo(21f, 14f)
            lineTo(21f, 12f)
            curveTo(21f, 7f, 17f, 3f, 12f, 3f)
            close()
            // чашки
            moveTo(3f, 14f); lineTo(8f, 14f); lineTo(8f, 21f); lineTo(5f, 21f); curveTo(3.9f, 21f, 3f, 20.1f, 3f, 19f); close()
            moveTo(16f, 14f); lineTo(21f, 14f); lineTo(21f, 19f); curveTo(21f, 20.1f, 20.1f, 21f, 19f, 21f); lineTo(16f, 21f); close()
        }
        .build()
}

@Composable
fun EqRoot() {
    var tab by rememberSaveable { mutableIntStateOf(0) }
    val snackbar = remember { SnackbarHostState() }
    LaunchedEffect(Unit) { EqRuntime.events.collect { snackbar.showSnackbar(it) } }
    val tabs = listOf("Эквалайзер" to EqIcon, "Наушники" to HeadphonesIcon, "Пресеты" to Icons.Filled.Star)

    Scaffold(
        containerColor = KColors.Bg,
        snackbarHost = {
            SnackbarHost(snackbar) { data -> Snackbar(snackbarData = data, containerColor = KColors.Sec, contentColor = KColors.Text) }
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
            when (tab) {
                0 -> EqScreen()
                1 -> HeadphonesScreen()
                else -> PresetsScreen()
            }
        }
    }
}

