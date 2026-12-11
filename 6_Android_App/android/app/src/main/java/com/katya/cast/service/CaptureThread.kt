package com.katya.cast.service

import android.media.AudioRecord
import android.os.Process
import android.util.Log
import com.katya.cast.core.Katya
import com.katya.cast.core.KatyaCore
import java.nio.ByteBuffer
import java.nio.ByteOrder

/**
 * Поток чтения AudioRecord с THREAD_PRIORITY_URGENT_AUDIO.
 * Один переиспользуемый DirectByteBuffer на 10 мс -> прямой JNI-вызов Rust (zero-copy, zero-alloc).
 */
class CaptureThread(
    private val opened: OpenedRecord,
    private val onFatal: (String) -> Unit,
) : Thread("KatyaCapture") {

    @Volatile
    private var running = true

    override fun run() {
        try {
            Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
        } catch (e: Exception) {
            Log.w(TAG, "setThreadPriority failed", e)
        }
        val rec = opened.record
        val bytesPerSample = if (opened.isFloat) 4 else 2
        val frameBytes = bytesPerSample * opened.channels.coerceAtLeast(1)
        val chunkBytes = (opened.sampleRate / 100).coerceAtLeast(64) * frameBytes
        val buf: ByteBuffer = ByteBuffer.allocateDirect(chunkBytes).order(ByteOrder.nativeOrder())

        try {
            rec.startRecording()
        } catch (e: Exception) {
            if (running) onFatal("Не удалось начать запись: ${e.message}")
            return
        }
        if (rec.recordingState != AudioRecord.RECORDSTATE_RECORDING) {
            if (running) onFatal("Запись не стартовала (источник занят другим приложением?)")
            return
        }
        Log.i(TAG, "Захват: ${opened.label}, блок $chunkBytes байт")
        val handle = Katya.handle
        var errors = 0
        while (running) {
            val n = rec.read(buf, chunkBytes, AudioRecord.READ_BLOCKING)
            when {
                n > 0 -> {
                    errors = 0
                    KatyaCore.nativePushAudio(handle, buf, n, opened.isFloat, opened.sampleRate, opened.channels)
                }
                n == 0 -> Unit
                !running -> break
                n == AudioRecord.ERROR_DEAD_OBJECT -> {
                    onFatal("Источник звука отключён системой")
                    break
                }
                else -> {
                    errors++
                    if (errors > 50) {
                        onFatal("Ошибка чтения AudioRecord: $n")
                        break
                    }
                    try {
                        Thread.sleep(5)
                    } catch (e: InterruptedException) {
                        break
                    }
                }
            }
        }
        Log.i(TAG, "Поток захвата завершён")
    }

    /** Остановить захват и освободить AudioRecord (идемпотентно). */
    fun shutdown() {
        running = false
        try {
            opened.record.stop()
        } catch (_: Exception) {
        }
        try {
            join(800)
        } catch (_: InterruptedException) {
        }
        try {
            opened.record.release()
        } catch (_: Exception) {
        }
    }

    companion object {
        private const val TAG = "KatyaCapture"
    }
}
