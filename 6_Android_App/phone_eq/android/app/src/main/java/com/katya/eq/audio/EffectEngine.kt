package com.katya.eq.audio

import android.media.audiofx.DynamicsProcessing
import android.util.Log
import com.katya.eq.core.Plan

data class EngineStatus(
    val active: Boolean = false,
    val sessions: Int = 0,
    val hasControl: Boolean = true,
    val error: String? = null,
)

/**
 * Владеет экземплярами `DynamicsProcessing` (системный FFT-эквалайзер + лимитер Android 9+).
 * Сессия 0 = глобальный микс (весь звук телефона), иные — сессии конкретных плееров.
 * Звук идёт напрямую через аудио-фреймворк: без перехвата, без доп. задержки на Bluetooth.
 */
class EffectEngine(private val onControlRegained: () -> Unit) {
    private val effects = LinkedHashMap<Int, DynamicsProcessing>()
    private val errors = LinkedHashMap<Int, String>()
    private var bandCount = 0
    private var lastPlan: Plan? = null

    @Synchronized
    fun status(): EngineStatus {
        val control = effects.values.all { runCatching { it.hasControl() }.getOrDefault(false) }
        val err = errors.values.firstOrNull()
        return EngineStatus(active = effects.isNotEmpty(), sessions = effects.size, hasControl = effects.isEmpty() || control, error = err)
    }

    /** Привести набор сессий к `target` и применить план ко всем. */
    @Synchronized
    fun apply(plan: Plan, target: Set<Int>) {
        if (plan.cutoffs.size != bandCount) {
            releaseAllLocked()
            bandCount = plan.cutoffs.size
        }
        (effects.keys - target).forEach(::releaseLocked)
        errors.keys.retainAll(target)
        (target - effects.keys).forEach(::createLocked)
        lastPlan = plan
        val dead = mutableListOf<Int>()
        for ((session, dp) in effects) {
            try {
                applyTo(dp, plan)
                errors.remove(session)
            } catch (e: Exception) {
                Log.w(TAG, "apply to session $session failed", e)
                dead += session
            }
        }
        // умерший эффект (например, перезапуск audioserver) — пересоздаём один раз
        for (s in dead) {
            releaseLocked(s)
            createLocked(s)
            effects[s]?.let { dp ->
                try {
                    applyTo(dp, plan)
                } catch (e: Exception) {
                    errors[s] = e.message ?: e.javaClass.simpleName
                    releaseLocked(s)
                }
            }
        }
    }

    @Synchronized
    fun releaseAll() = releaseAllLocked()

    private fun releaseAllLocked() {
        effects.keys.toList().forEach(::releaseLocked)
        errors.clear()
    }

    private fun createLocked(session: Int) {
        try {
            val cfg = DynamicsProcessing.Config.Builder(
                DynamicsProcessing.VARIANT_FAVOR_FREQUENCY_RESOLUTION,
                CHANNELS,
                true, bandCount,
                false, 0,
                false, 0,
                true,
            ).setPreferredFrameDuration(FRAME_MS).build()
            val dp = DynamicsProcessing(PRIORITY, session, cfg)
            dp.setControlStatusListener { _, granted -> if (granted) onControlRegained() }
            effects[session] = dp
            errors.remove(session)
        } catch (e: Throwable) {
            Log.w(TAG, "DynamicsProcessing(session=$session) failed", e)
            errors[session] = if (session == 0) {
                "Система не дала глобальный эффект (${e.message ?: e.javaClass.simpleName}). Переключите режим «По приложениям»."
            } else {
                "Сессия $session: ${e.message ?: e.javaClass.simpleName}"
            }
        }
    }

    private fun releaseLocked(session: Int) {
        effects.remove(session)?.let { dp ->
            try {
                dp.setEnabled(false)
            } catch (_: Exception) {
            }
            try {
                dp.release()
            } catch (_: Exception) {
            }
        }
    }

    private fun applyTo(dp: DynamicsProcessing, plan: Plan) {
        val n = plan.cutoffs.size
        val eq = DynamicsProcessing.Eq(true, true, n)
        for (i in 0 until n) {
            eq.setBand(i, DynamicsProcessing.EqBand(true, plan.cutoffs[i], plan.gains[i]))
        }
        dp.setPreEqAllChannelsTo(eq)
        dp.setInputGainbyChannel(0, plan.inputGainL)
        dp.setInputGainbyChannel(1, plan.inputGainR)
        val l = plan.limiter
        dp.setLimiterAllChannelsTo(
            DynamicsProcessing.Limiter(true, l.enabled, 0, l.attackMs, l.releaseMs, l.ratio, l.thresholdDb, l.postGainDb),
        )
        if (!dp.enabled) dp.setEnabled(true)
    }

    companion object {
        private const val TAG = "EffectEngine"
        private const val CHANNELS = 2
        private const val FRAME_MS = 10f
        /** Максимальный приоритет: наш эффект забирает управление у встроенных эквалайзеров плееров. */
        private const val PRIORITY = Int.MAX_VALUE
    }
}
