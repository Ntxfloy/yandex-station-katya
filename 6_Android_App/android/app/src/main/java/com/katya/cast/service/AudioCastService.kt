package com.katya.cast.service

import android.annotation.SuppressLint
import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionManager
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import androidx.core.content.IntentCompat
import com.katya.cast.KatyaApp
import com.katya.cast.R
import com.katya.cast.core.ConnState
import com.katya.cast.core.Katya
import com.katya.cast.ui.MainActivity
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject

/**
 * Foreground-служба трансляции звука на Станцию.
 *
 * Порядок для Android 14/15 (API 34–35) соблюдён строго:
 *  1. `startForeground(..., FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION)`;
 *  2. только потом `MediaProjectionManager.getMediaProjection(resultCode, data)`;
 *  3. `MediaProjection.registerCallback(...)` ДО создания AudioRecord;
 *  4. AudioRecord + поток захвата; WifiLock + WakeLock на время стрима.
 */
class AudioCastService : Service() {

    private val main = Handler(Looper.getMainLooper())
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var projection: MediaProjection? = null
    private var capture: CaptureThread? = null
    private var wifiLock: WifiManager.WifiLock? = null
    private var wakeLock: PowerManager.WakeLock? = null
    private var source = StreamSource.SYSTEM
    private var notifJob: Job? = null
    private var lastNotifKey = ""
    private var lastVolume = -1
    private var foreground = false

    private val projectionCallback = object : MediaProjection.Callback() {
        override fun onStop() {
            main.post { if (capture != null) stopStreaming("Захват звука остановлен системой") }
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_START -> handleStart(intent)
            ACTION_STOP -> stopStreaming(null)
            ACTION_VOL_UP -> volumeStep(10)
            ACTION_VOL_DOWN -> volumeStep(-10)
            else -> if (capture == null) stopStreaming(null)
        }
        return START_NOT_STICKY
    }

    private fun handleStart(intent: Intent) {
        val src = runCatching { StreamSource.valueOf(intent.getStringExtra(EXTRA_SOURCE) ?: "") }.getOrDefault(StreamSource.MIC)
        if (capture != null || projection != null) releaseCapture()
        source = src
        StreamController.update { it.copy(starting = true, running = false, error = null, source = src) }

        // 1) startForeground СТРОГО до getMediaProjection (иначе SecurityException на Android 14+)
        val type = when {
            src == StreamSource.SYSTEM && Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q -> ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION
            src == StreamSource.MIC && Build.VERSION.SDK_INT >= Build.VERSION_CODES.R -> ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE
            else -> 0
        }
        try {
            ServiceCompat.startForeground(this, NOTIF_ID, buildNotification("Катя Cast · запуск", sourceLabel()), type)
            foreground = true
        } catch (e: Exception) {
            Log.e(TAG, "startForeground failed", e)
            fail("Не удалось запустить службу: ${e.message}")
            return
        }

        // 2) источник звука
        val opened: OpenedRecord? = if (src == StreamSource.SYSTEM) {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) {
                fail("Захват системного звука требует Android 10+. Используйте «Рация».")
                return
            }
            val code = intent.getIntExtra(EXTRA_RESULT_CODE, 0)
            val data = IntentCompat.getParcelableExtra(intent, EXTRA_RESULT_DATA, Intent::class.java)
            if (data == null) {
                fail("Нет разрешения на захват звука")
                return
            }
            val mpm = getSystemService(MediaProjectionManager::class.java)
            val proj = try {
                mpm?.getMediaProjection(code, data)
            } catch (e: Exception) {
                Log.e(TAG, "getMediaProjection failed", e)
                null
            }
            if (proj == null) {
                fail("Система не выдала MediaProjection (повторите запуск)")
                return
            }
            // 3) callback ДО AudioRecord
            proj.registerCallback(projectionCallback, main)
            projection = proj
            AudioRecordFactory.openPlayback(proj)
        } else {
            AudioRecordFactory.openMic()
        }
        if (opened == null) {
            fail(if (src == StreamSource.SYSTEM) "Не удалось открыть захват системного звука" else "Микрофон недоступен")
            return
        }

        // 4) стрим
        acquireLocks()
        KatyaApp.wifi.bindStreamSocketNow()
        Katya.setMonitorActive(true)
        Katya.streamStart()
        val t = CaptureThread(opened) { msg -> main.post { if (capture != null) stopStreaming(msg) } }
        capture = t
        t.start()
        StreamController.update { it.copy(running = true, starting = false, source = src, info = opened.label, error = null) }
        startNotificationUpdater()
        Log.i(TAG, "Трансляция запущена: ${opened.label}")
    }

    private fun fail(msg: String) {
        Log.w(TAG, msg)
        stopStreaming(msg)
    }

    private fun stopStreaming(reason: String?) {
        releaseCapture()
        StreamController.update { it.copy(running = false, starting = false, error = reason) }
        if (foreground) {
            ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
            foreground = false
        }
        stopSelf()
    }

    private fun releaseCapture() {
        notifJob?.cancel()
        notifJob = null
        capture?.shutdown()
        capture = null
        Katya.streamStop()
        projection?.let { p ->
            try {
                p.unregisterCallback(projectionCallback)
            } catch (_: Exception) {
            }
            try {
                p.stop()
            } catch (_: Exception) {
            }
        }
        projection = null
        releaseLocks()
    }

    @Suppress("DEPRECATION")
    @SuppressLint("WakelockTimeout")
    private fun acquireLocks() {
        try {
            val wm = applicationContext.getSystemService(WifiManager::class.java)
            val mode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) WifiManager.WIFI_MODE_FULL_LOW_LATENCY else WifiManager.WIFI_MODE_FULL_HIGH_PERF
            wifiLock = wm?.createWifiLock(mode, "KatyaCast:wifi")?.apply {
                setReferenceCounted(false)
                acquire()
            }
        } catch (e: Exception) {
            Log.w(TAG, "WifiLock failed", e)
        }
        try {
            val pm = getSystemService(PowerManager::class.java)
            wakeLock = pm?.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "KatyaCast:stream")?.apply {
                setReferenceCounted(false)
                acquire(12 * 60 * 60 * 1000L)
            }
        } catch (e: Exception) {
            Log.w(TAG, "WakeLock failed", e)
        }
    }

    private fun releaseLocks() {
        try {
            wifiLock?.takeIf { it.isHeld }?.release()
        } catch (_: Exception) {
        }
        wifiLock = null
        try {
            wakeLock?.takeIf { it.isHeld }?.release()
        } catch (_: Exception) {
        }
        wakeLock = null
    }

    private fun volumeStep(delta: Int) {
        scope.launch {
            val r = Katya.api("volume_step", JSONObject().put("delta", delta))
            if (r.ok) {
                lastVolume = r.obj?.optInt("volume", -1) ?: -1
                lastNotifKey = ""
                updateNotification()
            }
            if (capture == null && !foreground) stopSelf()
        }
    }

    private fun startNotificationUpdater() {
        notifJob?.cancel()
        notifJob = scope.launch {
            while (isActive) {
                updateNotification()
                delay(1000)
            }
        }
    }

    private suspend fun updateNotification() {
        if (!foreground) return
        val st = withContext(Dispatchers.Default) { Katya.state() }
        if (st.status != null && st.status.volume >= 0 && lastVolume < 0) lastVolume = st.status.volume
        val live = when {
            st.tone -> "Тест звука"
            st.conn == ConnState.SEARCHING -> "Поиск Станции…"
            st.conn == ConnState.NO_NETWORK -> "Нет Wi-Fi"
            st.silent -> "Тишина"
            else -> "LIVE"
        }
        val ip = st.ip.ifEmpty { "—" }
        val vol = if (lastVolume >= 0) " · громкость $lastVolume%" else ""
        val title = "Катя Cast · $live"
        val text = "Станция $ip · ${sourceLabel()}$vol"
        val key = "$title|$text"
        if (key == lastNotifKey) return
        lastNotifKey = key
        try {
            getSystemService(NotificationManager::class.java)?.notify(NOTIF_ID, buildNotification(title, text))
        } catch (e: Exception) {
            Log.w(TAG, "notify failed", e)
        }
    }

    private fun sourceLabel(): String = if (source == StreamSource.SYSTEM) "Системный звук" else "Рация"

    private fun buildNotification(title: String, text: String): Notification {
        val flags = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        val open = PendingIntent.getActivity(
            this, 0,
            Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP),
            flags,
        )
        fun action(action: String, code: Int): PendingIntent =
            PendingIntent.getService(this, code, Intent(this, AudioCastService::class.java).setAction(action), flags)
        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(title)
            .setContentText(text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(text))
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setSilent(true)
            .setShowWhen(false)
            .setCategory(NotificationCompat.CATEGORY_SERVICE)
            .setPriority(NotificationCompat.PRIORITY_LOW)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .setColor(0xFF34D399.toInt())
            .setContentIntent(open)
            .addAction(0, "Тише −10%", action(ACTION_VOL_DOWN, 2))
            .addAction(0, "Громче +10%", action(ACTION_VOL_UP, 3))
            .addAction(0, "Стоп", action(ACTION_STOP, 1))
            .build()
    }

    override fun onDestroy() {
        releaseCapture()
        StreamController.update { it.copy(running = false, starting = false) }
        scope.cancel()
        super.onDestroy()
    }

    companion object {
        private const val TAG = "KatyaCast"
        const val CHANNEL_ID = "katya_cast"
        const val NOTIF_ID = 17788
        const val ACTION_START = "com.katya.cast.action.START"
        const val ACTION_STOP = "com.katya.cast.action.STOP"
        const val ACTION_VOL_UP = "com.katya.cast.action.VOL_UP"
        const val ACTION_VOL_DOWN = "com.katya.cast.action.VOL_DOWN"
        const val EXTRA_SOURCE = "source"
        const val EXTRA_RESULT_CODE = "result_code"
        const val EXTRA_RESULT_DATA = "result_data"

        fun startSystem(ctx: Context, resultCode: Int, data: Intent) {
            val i = Intent(ctx, AudioCastService::class.java)
                .setAction(ACTION_START)
                .putExtra(EXTRA_SOURCE, StreamSource.SYSTEM.name)
                .putExtra(EXTRA_RESULT_CODE, resultCode)
                .putExtra(EXTRA_RESULT_DATA, data)
            ContextCompat.startForegroundService(ctx, i)
        }

        fun startMic(ctx: Context) {
            val i = Intent(ctx, AudioCastService::class.java)
                .setAction(ACTION_START)
                .putExtra(EXTRA_SOURCE, StreamSource.MIC.name)
            ContextCompat.startForegroundService(ctx, i)
        }

        fun stop(ctx: Context) {
            if (!StreamController.state.value.running && !StreamController.state.value.starting) return
            try {
                ctx.startService(Intent(ctx, AudioCastService::class.java).setAction(ACTION_STOP))
            } catch (e: Exception) {
                Log.w(TAG, "stop failed", e)
            }
        }
    }
}
