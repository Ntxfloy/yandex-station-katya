package com.katya.eq.ui

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color

object KColors {
    val Bg = Color(0xFF0B0E14)
    val Surface = Color(0xFF131823)
    val Field = Color(0xFF0F141E)
    val Border = Color(0xFF232C3F)
    val Text = Color(0xFFEEF2F8)
    val Muted = Color(0xFF8895AD)
    val Accent = Color(0xFF34D399)
    val AccentBg = Color(0x1F34D399)
    val OnAccent = Color(0xFF04150E)
    val Violet = Color(0xFFA78BFA)
    val Danger = Color(0xFFF87171)
    val DangerBg = Color(0x24F87171)
    val Warn = Color(0xFFFBBF24)
    val Sec = Color(0xFF1F283A)
}

private val Scheme = darkColorScheme(
    primary = KColors.Accent,
    onPrimary = KColors.OnAccent,
    secondary = KColors.Violet,
    background = KColors.Bg,
    onBackground = KColors.Text,
    surface = KColors.Surface,
    onSurface = KColors.Text,
    surfaceVariant = KColors.Field,
    onSurfaceVariant = KColors.Muted,
    surfaceContainer = KColors.Surface,
    surfaceContainerHigh = KColors.Surface,
    surfaceContainerHighest = KColors.Sec,
    outline = KColors.Border,
    error = KColors.Danger,
)

@Composable
fun EqTheme(content: @Composable () -> Unit) {
    MaterialTheme(colorScheme = Scheme, content = content)
}
