package com.katya.cast.core

import android.content.Context
import android.util.Log
import com.katya.cast.data.Prefs
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject

/**
 * Единственный владелец handle Rust-ядра на всё время жизни процесса.
 * Блокирующие вызовы (сеть) завёрнуты в suspend + Dispatchers.IO.
 */
object Katya {
    private const val TAG = "Katya"

    @Volatile
    var handle: Long = 0L
        private set

    @Volatile
    var initError: String? = null
        private set

    val ready: Boolean get() = handle != 0L

    @Synchronized
    fun init(ctx: Context) {
        if (handle != 0L) return
        val p = Prefs(ctx)
        val cfg = JSONObject()
            .put("last_ip", p.lastIp)
            .put("http_port", p.httpPort)
            .put("udp_port", p.udpPort)
            .put("fixed_gain", p.gain.toDouble())
            .put("auto_gain", p.autoGain)
            .put("poll_interval_ms", 2000)
        EqSettings.parse(p.eqJson)?.let { cfg.put("eq", it.toJson()) }
        try {
            handle = KatyaCore.nativeCreate(cfg.toString())
            initError = if (handle == 0L) "Ядро не запустилось (см. logcat, тег KatyaCore)" else null
        } catch (t: Throwable) {
            initError = "Не загружена libkatya_core.so (${t.javaClass.simpleName}): соберите через build_android.ps1"
            Log.e(TAG, "native init failed", t)
        }
    }

    private inline fun <T> safe(block: () -> T): T? = try {
        block()
    } catch (t: Throwable) {
        Log.e(TAG, "native call failed", t)
        null
    }

    fun state(): EngineState =
        if (!ready) EngineState.EMPTY.copy(lastError = initError ?: "") else EngineState.parse(safe { KatyaCore.nativeGetState(handle) })

    suspend fun api(method: String, arg: JSONObject = JSONObject()): ApiResult = withContext(Dispatchers.IO) {
        if (!ready) ApiResult.fail(initError ?: "Ядро не загружено")
        else ApiResult.parse(safe { KatyaCore.nativeApi(handle, method, arg.toString()) })
    }

    suspend fun discover(): ApiResult = withContext(Dispatchers.IO) {
        if (!ready) ApiResult.fail(initError ?: "Ядро не загружено")
        else ApiResult.parse(safe { KatyaCore.nativeDiscover(handle) })
    }

    suspend fun setTarget(ip: String, httpPort: Int, udpPort: Int): ApiResult = withContext(Dispatchers.IO) {
        if (!ready) ApiResult.fail(initError ?: "Ядро не загружено")
        else ApiResult.parse(safe { KatyaCore.nativeSetTarget(handle, ip, httpPort, udpPort) })
    }

    suspend fun testTone(): ApiResult = withContext(Dispatchers.IO) {
        if (!ready) ApiResult.fail(initError ?: "Ядро не загружено")
        else ApiResult.parse(safe { KatyaCore.nativeTestTone(handle) })
    }

    /** Эквалайзер: без сети, доли миллисекунды, но всё равно зовите вне main-потока. */
    fun eq(method: String, arg: String = ""): ApiResult =
        if (!ready) ApiResult.fail(initError ?: "Ядро не загружено")
        else ApiResult.parse(safe { KatyaCore.nativeEq(handle, method, arg) })

    fun setNetwork(interfacesJson: String, wifiConnected: Boolean) {
        if (ready) safe { KatyaCore.nativeSetNetwork(handle, interfacesJson, wifiConnected) }
    }

    fun setMonitorActive(active: Boolean) {
        if (ready) safe { KatyaCore.nativeSetMonitorActive(handle, active) }
    }

    fun requestRescan() {
        if (ready) safe { KatyaCore.nativeRequestRescan(handle) }
    }

    fun streamStart() {
        if (ready) safe { KatyaCore.nativeStreamStart(handle) }
    }

    fun streamStop() {
        if (ready) safe { KatyaCore.nativeStreamStop(handle) }
    }

    fun setGain(g: Float): Float = if (ready) safe { KatyaCore.nativeSetGain(handle, g) } ?: g else g

    fun setAutoGain(on: Boolean) {
        if (ready) safe { KatyaCore.nativeSetAutoGain(handle, on) }
    }

    fun readMetrics(out: LongArray): Boolean = ready && (safe { KatyaCore.nativeReadMetrics(handle, out) } ?: -1) > 0

    fun socketFd(): Int = if (ready) safe { KatyaCore.nativeGetSocketFd(handle) } ?: -1 else -1

    fun recreateSocket(): Int = if (ready) safe { KatyaCore.nativeRecreateSocket(handle) } ?: -1 else -1
}
