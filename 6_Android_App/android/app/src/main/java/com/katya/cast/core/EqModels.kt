package com.katya.cast.core

import org.json.JSONArray
import org.json.JSONObject
import kotlin.math.abs

/** Зеркало `eq::EqSettings` в Rust (имена полей JSON совпадают 1-в-1). */
data class EqSettings(
    val enabled: Boolean = true,
    val bands: List<Float> = List(BANDS) { 0f },
    val preampDb: Float = 0f,
    val bassDb: Float = 0f,
    val bassHz: Float = 100f,
    val trebleDb: Float = 0f,
    val hpfHz: Float = 0f,
    val virtualBass: Float = 0f,
    val autoHeadroom: Boolean = true,
) {
    fun toJson(): JSONObject = JSONObject()
        .put("enabled", enabled)
        .put("bands", JSONArray(bands.map { it.toDouble() }))
        .put("preamp_db", preampDb.toDouble())
        .put("bass_db", bassDb.toDouble())
        .put("bass_hz", bassHz.toDouble())
        .put("treble_db", trebleDb.toDouble())
        .put("hpf_hz", hpfHz.toDouble())
        .put("virtual_bass", virtualBass.toDouble())
        .put("auto_headroom", autoHeadroom)

    /** Одинаково звучит (игнорируем флаг enabled и погрешность float). */
    fun sameSound(o: EqSettings): Boolean {
        fun eq(a: Float, b: Float) = abs(a - b) < 0.01f
        if (bands.size != o.bands.size) return false
        if (bands.indices.any { !eq(bands[it], o.bands[it]) }) return false
        val bassSame = eq(bassDb, o.bassDb) && (bassDb == 0f || eq(bassHz, o.bassHz))
        return bassSame && eq(preampDb, o.preampDb) && eq(trebleDb, o.trebleDb) && eq(hpfHz, o.hpfHz) &&
            eq(virtualBass, o.virtualBass) && autoHeadroom == o.autoHeadroom
    }

    fun withBand(i: Int, db: Float): EqSettings =
        if (i !in bands.indices) this else copy(bands = bands.toMutableList().also { it[i] = db })

    companion object {
        const val BANDS = 10
        val BAND_LABELS = listOf("31", "62", "125", "250", "500", "1k", "2k", "4k", "8k", "16k")
        val FLAT = EqSettings()

        fun from(o: JSONObject?): EqSettings {
            if (o == null) return FLAT
            val arr = o.optJSONArray("bands")
            val bands = if (arr != null && arr.length() == BANDS) List(BANDS) { arr.optDouble(it, 0.0).toFloat() } else FLAT.bands
            fun f(k: String, d: Float) = o.optDouble(k, d.toDouble()).toFloat().let { if (it.isNaN()) d else it }
            return EqSettings(
                enabled = o.optBoolean("enabled", true),
                bands = bands,
                preampDb = f("preamp_db", 0f),
                bassDb = f("bass_db", 0f),
                bassHz = f("bass_hz", 100f),
                trebleDb = f("treble_db", 0f),
                hpfHz = f("hpf_hz", 0f),
                virtualBass = f("virtual_bass", 0f),
                autoHeadroom = o.optBoolean("auto_headroom", true),
            )
        }

        fun parse(json: String?): EqSettings? = try {
            if (json.isNullOrBlank()) null else from(JSONObject(json))
        } catch (_: Exception) {
            null
        }
    }
}

/** Снимок `eq::snapshot_json`: настройки + АЧХ для графика. */
data class EqState(
    val settings: EqSettings = EqSettings.FLAT,
    val headroomDb: Float = 0f,
    val peakDb: Float = 0f,
    val effectivePreampDb: Float = 0f,
    val freqs: List<Float> = emptyList(),
    val curve: List<Float> = emptyList(),
    val loaded: Boolean = false,
) {
    companion object {
        fun from(o: JSONObject?): EqState? {
            if (o == null) return null
            val fr = o.optJSONArray("freqs") ?: JSONArray()
            val cv = o.optJSONArray("curve") ?: JSONArray()
            return EqState(
                settings = EqSettings.from(o.optJSONObject("settings")),
                headroomDb = o.optDouble("headroom_db", 0.0).toFloat(),
                peakDb = o.optDouble("peak_db", 0.0).toFloat(),
                effectivePreampDb = o.optDouble("effective_preamp_db", 0.0).toFloat(),
                freqs = List(fr.length()) { fr.optDouble(it, 20.0).toFloat() },
                curve = List(cv.length()) { cv.optDouble(it, 0.0).toFloat() },
                loaded = true,
            )
        }
    }
}

data class EqPreset(
    val id: String,
    val name: String,
    val hint: String,
    val settings: EqSettings,
    val builtin: Boolean,
) {
    fun toJson(): JSONObject = JSONObject().put("name", name).put("settings", settings.toJson())

    companion object {
        fun builtinFrom(o: JSONObject): EqPreset = EqPreset(
            id = o.str("id"),
            name = o.str("name"),
            hint = o.str("hint"),
            settings = EqSettings.from(o.optJSONObject("settings")),
            builtin = true,
        )

        fun userFrom(o: JSONObject): EqPreset? {
            val name = o.str("name").trim()
            if (name.isEmpty()) return null
            return EqPreset("user:$name", name, "Ваш пресет", EqSettings.from(o.optJSONObject("settings")), builtin = false)
        }

        fun parseUserList(json: String): List<EqPreset> = try {
            val arr = JSONArray(json.ifBlank { "[]" })
            List(arr.length()) { arr.optJSONObject(it) }.mapNotNull { it?.let(::userFrom) }
        } catch (_: Exception) {
            emptyList()
        }

        fun userListJson(list: List<EqPreset>): String = JSONArray(list.filter { !it.builtin }.map { it.toJson() }).toString()
    }
}
