package com.katya.cast

import android.app.Application
import android.app.NotificationChannel
import android.app.NotificationManager
import com.katya.cast.core.Katya
import com.katya.cast.net.WifiNetworkHelper
import com.katya.cast.service.AudioCastService

class KatyaApp : Application() {

    lateinit var wifiHelper: WifiNetworkHelper
        private set

    override fun onCreate() {
        super.onCreate()
        instance = this
        createNotificationChannel()
        Katya.init(this)
        wifiHelper = WifiNetworkHelper(this).also { it.start() }
    }

    private fun createNotificationChannel() {
        val nm = getSystemService(NotificationManager::class.java) ?: return
        val ch = NotificationChannel(
            AudioCastService.CHANNEL_ID,
            getString(R.string.notif_channel),
            NotificationManager.IMPORTANCE_LOW,
        ).apply {
            description = getString(R.string.notif_channel_desc)
            setShowBadge(false)
            enableVibration(false)
            setSound(null, null)
        }
        nm.createNotificationChannel(ch)
    }

    companion object {
        lateinit var instance: KatyaApp
            private set

        val wifi: WifiNetworkHelper get() = instance.wifiHelper
    }
}
