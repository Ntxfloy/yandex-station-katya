package com.katya.cast.service

import android.annotation.SuppressLint
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioPlaybackCaptureConfiguration
import android.media.AudioRecord
import android.media.MediaRecorder
import android.media.projection.MediaProjection
import android.os.Build
import android.util.Log
import androidx.annotation.RequiresApi

data class OpenedRecord(
    val record: AudioRecord,
    val isFloat: Boolean,
    val sampleRate: Int,
    val channels: Int,
    val label: String,
)

/** Открытие AudioRecord с цепочкой fallback-ов — без крашей на MIUI/HyperOS/OneUI/Pixel. */
object AudioRecordFactory {
    private const val TAG = "KatyaRec"

    /** Системный звук (Android 10+): 48 кГц stereo float, затем 16-bit, затем 44.1 кГц. */
    @RequiresApi(Build.VERSION_CODES.Q)
    fun openPlayback(projection: MediaProjection): OpenedRecord? {
        val cfg = try {
            AudioPlaybackCaptureConfiguration.Builder(projection)
                .addMatchingUsage(AudioAttributes.USAGE_MEDIA)
                .addMatchingUsage(AudioAttributes.USAGE_GAME)
                .addMatchingUsage(AudioAttributes.USAGE_UNKNOWN)
                .build()
        } catch (e: Exception) {
            Log.e(TAG, "AudioPlaybackCaptureConfiguration failed", e)
            return null
        }
        val attempts = listOf(
            AudioFormat.ENCODING_PCM_FLOAT to 48_000,
            AudioFormat.ENCODING_PCM_16BIT to 48_000,
            AudioFormat.ENCODING_PCM_FLOAT to 44_100,
            AudioFormat.ENCODING_PCM_16BIT to 44_100,
        )
        for ((enc, rate) in attempts) {
            val rec = build(rate, AudioFormat.CHANNEL_IN_STEREO, enc) { it.setAudioPlaybackCaptureConfig(cfg) } ?: continue
            val isFloat = enc == AudioFormat.ENCODING_PCM_FLOAT
            return OpenedRecord(
                rec, isFloat, rec.sampleRate, rec.channelCount,
                "Системный звук · ${rec.sampleRate} Гц · ${if (isFloat) "float32" else "16-bit"} · ${rec.channelCount} кан.",
            )
        }
        return null
    }

    /** Рация: микрофон (Android 8+), VOICE_COMMUNICATION (AEC/NS) -> MIC, 48/44.1/16 кГц mono 16-bit. */
    fun openMic(): OpenedRecord? {
        val sources = listOf(
            MediaRecorder.AudioSource.VOICE_COMMUNICATION to "голосовой (AEC)",
            MediaRecorder.AudioSource.MIC to "микрофон",
        )
        for ((src, name) in sources) {
            for (rate in listOf(48_000, 44_100, 16_000)) {
                val rec = build(rate, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT) { it.setAudioSource(src) } ?: continue
                return OpenedRecord(rec, false, rec.sampleRate, rec.channelCount, "Рация · $name · ${rec.sampleRate} Гц · mono")
            }
        }
        return null
    }

    @SuppressLint("MissingPermission") // RECORD_AUDIO запрашивается в MainActivity до старта службы
    private fun build(rate: Int, channelMask: Int, encoding: Int, configure: (AudioRecord.Builder) -> Unit): AudioRecord? {
        val bytesPerSample = if (encoding == AudioFormat.ENCODING_PCM_FLOAT) 4 else 2
        val channels = if (channelMask == AudioFormat.CHANNEL_IN_STEREO) 2 else 1
        val min = try {
            AudioRecord.getMinBufferSize(rate, channelMask, encoding)
        } catch (e: Exception) {
            -1
        }
        if (min <= 0) return null
        // внутреннее кольцо ≥ 100 мс: защита от провалов планировщика, задержку не добавляет (читаем по 10 мс)
        val size = maxOf(min * 2, rate / 10 * bytesPerSample * channels)
        return try {
            val format = AudioFormat.Builder()
                .setEncoding(encoding)
                .setSampleRate(rate)
                .setChannelMask(channelMask)
                .build()
            val b = AudioRecord.Builder().setAudioFormat(format).setBufferSizeInBytes(size)
            configure(b)
            val r = b.build()
            if (r.state != AudioRecord.STATE_INITIALIZED) {
                r.release()
                null
            } else {
                r
            }
        } catch (e: Exception) {
            Log.w(TAG, "AudioRecord($rate Hz, mask=$channelMask, enc=$encoding) failed: ${e.message}")
            null
        }
    }
}
