package com.katya.cast.ui

import android.Manifest
import android.content.ActivityNotFoundException
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.media.projection.MediaProjectionConfig
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.viewModels
import androidx.core.content.ContextCompat
import com.katya.cast.service.AudioCastService
import com.katya.cast.service.StreamSource
import com.katya.cast.ui.theme.KatyaTheme

class MainActivity : ComponentActivity() {

    private val vm: MainViewModel by viewModels()
    private val eqVm: EqViewModel by viewModels()
    private var pendingSource: StreamSource? = null

    private val permLauncher = registerForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { res ->
        val src = pendingSource ?: return@registerForActivityResult
        val audioOk = res[Manifest.permission.RECORD_AUDIO] ?: has(Manifest.permission.RECORD_AUDIO)
        if (!audioOk) {
            pendingSource = null
            vm.toast("Без доступа к записи звука трансляция невозможна (нужна и для захвата системного звука)")
            return@registerForActivityResult
        }
        proceed(src)
    }

    private val projectionLauncher = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { r ->
        val data = r.data
        pendingSource = null
        if (r.resultCode == RESULT_OK && data != null) {
            // Служба сама вызовет startForeground(MEDIA_PROJECTION) ДО getMediaProjection()
            AudioCastService.startSystem(this, r.resultCode, data)
        } else {
            vm.toast("Захват системного звука отклонён")
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge(
            statusBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
            navigationBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
        )
        super.onCreate(savedInstanceState)
        setContent {
            KatyaTheme {
                KatyaRoot(
                    vm = vm,
                    eqVm = eqVm,
                    onStartStream = ::requestStart,
                    onStopStream = { AudioCastService.stop(this) },
                )
            }
        }
    }

    override fun onStart() {
        super.onStart()
        vm.setVisible(true)
    }

    override fun onStop() {
        vm.setVisible(false)
        super.onStop()
    }

    private fun has(p: String) = ContextCompat.checkSelfPermission(this, p) == PackageManager.PERMISSION_GRANTED

    private fun requestStart(src: StreamSource) {
        if (src == StreamSource.SYSTEM && Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) {
            vm.toast("Захват системного звука доступен с Android 10 — используйте «Рацию»")
            return
        }
        pendingSource = src
        val perms = mutableListOf(Manifest.permission.RECORD_AUDIO)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) perms += Manifest.permission.POST_NOTIFICATIONS
        val missing = perms.filterNot(::has)
        if (missing.isEmpty()) proceed(src) else permLauncher.launch(missing.toTypedArray())
    }

    private fun proceed(src: StreamSource) {
        if (src == StreamSource.MIC) {
            pendingSource = null
            AudioCastService.startMic(this)
            return
        }
        val mpm = getSystemService(MediaProjectionManager::class.java)
        if (mpm == null) {
            vm.toast("MediaProjection недоступен на этом устройстве")
            return
        }
        // Android 14+: запрашиваем захват всего экрана — иначе при выборе «одно приложение» звук других приложений не захватится
        val intent: Intent = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            mpm.createScreenCaptureIntent(MediaProjectionConfig.createConfigForDefaultDisplay())
        } else {
            mpm.createScreenCaptureIntent()
        }
        try {
            projectionLauncher.launch(intent)
        } catch (e: ActivityNotFoundException) {
            pendingSource = null
            vm.toast("На устройстве нет системного диалога захвата экрана")
        }
    }
}
