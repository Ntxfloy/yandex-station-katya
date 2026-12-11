package com.katya.eq.service

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Build
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService
import com.katya.eq.EqRuntime

/** После перезагрузки / обновления APK возвращаем эквалайзер, если он был включён. */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent?) {
        EqRuntime.init(context)
        if (EqRuntime.state.value.enabled) EqService.start(context)
    }
}

/** Плееры сообщают свои аудио-сессии (нужно для режима «По приложениям»). */
class SessionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent?) {
        EqRuntime.init(context)
        EqRuntime.handleSessionIntent(intent)
    }
}

/** Плитка в шторке: вкл/выкл эквалайзер в один тап, подпись — активный профиль. */
class EqTileService : TileService() {
    override fun onStartListening() {
        super.onStartListening()
        EqRuntime.init(this)
        refresh()
    }

    override fun onClick() {
        super.onClick()
        EqRuntime.init(this)
        EqRuntime.setEnabled(!EqRuntime.state.value.enabled)
        refresh()
    }

    private fun refresh() {
        val t = qsTile ?: return
        val st = EqRuntime.state.value
        t.state = if (st.enabled) Tile.STATE_ACTIVE else Tile.STATE_INACTIVE
        t.label = "Katya EQ"
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) t.subtitle = if (st.enabled) st.active.name else "Выкл"
        t.updateTile()
    }
}
