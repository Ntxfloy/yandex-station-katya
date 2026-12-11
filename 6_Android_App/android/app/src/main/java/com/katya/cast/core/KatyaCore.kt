package com.katya.cast.core

import java.nio.ByteBuffer

/**
 * Тонкие JNI-объявления для `libkatya_core.so` (rust_core/src/jni_bridge.rs).
 * Имена методов должны совпадать с `Java_com_katya_cast_core_KatyaCore_*` в Rust.
 * Все строковые ответы — JSON-конверт `{"ok":true,"data":...}` / `{"ok":false,"error":"..."}`.
 */
object KatyaCore {
    init {
        System.loadLibrary("katya_core")
    }

    @JvmStatic external fun nativeCreate(configJson: String): Long
    @JvmStatic external fun nativeDestroy(handle: Long)

    /** raw fd UDP-сокета для `Network.bindSocket`. */
    @JvmStatic external fun nativeGetSocketFd(handle: Long): Int
    /** Пересоздать UDP-сокет (новая Wi-Fi сеть) и вернуть новый fd. */
    @JvmStatic external fun nativeRecreateSocket(handle: Long): Int

    @JvmStatic external fun nativeSetTarget(handle: Long, ip: String, httpPort: Int, udpPort: Int): String?
    @JvmStatic external fun nativeSetNetwork(handle: Long, interfacesJson: String, wifiConnected: Boolean)
    @JvmStatic external fun nativeSetMonitorActive(handle: Long, active: Boolean)
    @JvmStatic external fun nativeRequestRescan(handle: Long)
    /** Блокирующий турбо-поиск — вызывать только с Dispatchers.IO. */
    @JvmStatic external fun nativeDiscover(handle: Long): String?
    @JvmStatic external fun nativeGetState(handle: Long): String?

    @JvmStatic external fun nativeStreamStart(handle: Long)
    @JvmStatic external fun nativeStreamStop(handle: Long)

    /** Горячий путь: zero-copy чтение DirectByteBuffer в Rust. Возвращает число отправленных пакетов. */
    @JvmStatic external fun nativePushAudio(
        handle: Long,
        buffer: ByteBuffer,
        lenBytes: Int,
        isFloat: Boolean,
        srcRate: Int,
        srcCh: Int,
    ): Int

    /** Метрики в предвыделенный LongArray(16) без аллокаций (см. [Metrics]). */
    @JvmStatic external fun nativeReadMetrics(handle: Long, out: LongArray): Int

    @JvmStatic external fun nativeSetGain(handle: Long, gain: Float): Float
    @JvmStatic external fun nativeSetAutoGain(handle: Long, enabled: Boolean)
    @JvmStatic external fun nativeTestTone(handle: Long): String?

    /** Эквалайзер (локально, быстро): method = get | set | preview | presets, argJson = EqSettings. */
    @JvmStatic external fun nativeEq(handle: Long, method: String, argJson: String): String?

    /** Универсальный вызов HTTP API Станции (блокирующий — Dispatchers.IO). */
    @JvmStatic external fun nativeApi(handle: Long, method: String, argJson: String): String?
}
