package com.katya.eq.core

import org.json.JSONArray
import org.json.JSONObject
import kotlin.math.abs

private fun JSONObject.f(k: String, d: Float): Float = optDouble(k, d.toDouble()).toFloat().let { if (it.isNaN()) d else it }

private fun JSONArray?.floats(): List<Float> = if (this == null) emptyList() else List(length()) { optDouble(it, 0.0).toFloat() }

private fun JSONObject.s(k: String): String = if (isNull(k)) "" else optString(k, "")

/** Зеркало `curve::EqSettings` (Rust). */
data class EqSettings(
    val bands: List<Float> = List(BANDS) { 0f },
    val preampDb: Float = 0f,
    val bassDb: Float = 0f,
    val bassHz: Float = 100f,
    val trebleDb: Float = 0f,
    val trebleHz: Float = 6000f,
    val autoHeadroom: Boolean = true,
    val limiter: Boolean = true,
    val balance: Float = 0f,
    val autoeqStrength: Float = 1f,
) {
    fun toJson(): JSONObject = JSONObject()
        .put("bands", JSONArray(bands.map { it.toDouble() }))
        .put("preamp_db", preampDb.toDouble())
        .put("bass_db", bassDb.toDouble())
        .put("bass_hz", bassHz.toDouble())
        .put("treble_db", trebleDb.toDouble())
        .put("treble_hz", trebleHz.toDouble())
        .put("auto_headroom", autoHeadroom)
        .put("limiter", limiter)
        .put("balance", balance.toDouble())
        .put("autoeq_strength", autoeqStrength.toDouble())

    fun withBand(i: Int, db: Float): EqSettings =
        if (i !in bands.indices) this else copy(bands = bands.toMutableList().also { it[i] = db })

    companion object {
        const val BANDS = 10
        val BAND_LABELS = listOf("31", "62", "125", "250", "500", "1k", "2k", "4k", "8k", "16k")
        val BAND_HZ = listOf(31f, 62f, 125f, 250f, 500f, 1000f, 2000f, 4000f, 8000f, 16000f)

        fun from(o: JSONObject?): EqSettings {
            if (o == null) return EqSettings()
            val b = o.optJSONArray("bands").floats()
            return EqSettings(
                bands = if (b.size == BANDS) b else List(BANDS) { 0f },
                preampDb = o.f("preamp_db", 0f),
                bassDb = o.f("bass_db", 0f),
                bassHz = o.f("bass_hz", 100f),
                trebleDb = o.f("treble_db", 0f),
                trebleHz = o.f("treble_hz", 6000f),
                autoHeadroom = o.optBoolean("auto_headroom", true),
                limiter = o.optBoolean("limiter", true),
                balance = o.f("balance", 0f),
                autoeqStrength = o.f("autoeq_strength", 1f),
            )
        }
    }
}

/** Коррекция AutoEq для конкретной модели наушников. */
data class AutoEqProfile(val name: String, val source: String, val points: List<Pair<Float, Float>>) {
    fun toJson(): JSONObject = JSONObject().put("name", name).put("source", source).put("points", EqCore.pointsJson(points))

    companion object {
        fun from(o: JSONObject?): AutoEqProfile? {
            if (o == null) return null
            val a = o.optJSONArray("points") ?: return null
            val pts = List(a.length()) {
                val p = a.optJSONArray(it)
                (p?.optDouble(0, 1000.0)?.toFloat() ?: 1000f) to (p?.optDouble(1, 0.0)?.toFloat() ?: 0f)
            }
            if (pts.size < 2) return null
            return AutoEqProfile(o.s("name").ifEmpty { "AutoEq" }, o.s("source"), pts)
        }
    }
}

/** Профиль: настройки + (опционально) коррекция AutoEq. Привязывается к устройствам вывода. */
data class Profile(val id: String, val name: String, val settings: EqSettings = EqSettings(), val autoEq: AutoEqProfile? = null) {
    fun toJson(): JSONObject = JSONObject().put("id", id).put("name", name).put("settings", settings.toJson())
        .also { o -> autoEq?.let { o.put("autoeq", it.toJson()) } }

    companion object {
        val DEFAULT = Profile("main", "Основной")

        fun from(o: JSONObject?): Profile? {
            if (o == null) return null
            val id = o.s("id").ifEmpty { return null }
            return Profile(id, o.s("name").ifEmpty { "Профиль" }, EqSettings.from(o.optJSONObject("settings")), AutoEqProfile.from(o.optJSONObject("autoeq")))
        }
    }
}

/** Встроенный пресет из Rust: меняет только тональность (полосы, бас, верха). */
data class Preset(
    val id: String,
    val name: String,
    val hint: String,
    val bands: List<Float>,
    val bassDb: Float,
    val bassHz: Float,
    val trebleDb: Float,
    val trebleHz: Float,
) {
    fun applyTo(s: EqSettings): EqSettings = s.copy(bands = bands, bassDb = bassDb, bassHz = bassHz, trebleDb = trebleDb, trebleHz = trebleHz)

    fun matches(s: EqSettings): Boolean {
        fun eq(a: Float, b: Float) = abs(a - b) < 0.01f
        if (s.bands.size != bands.size || bands.indices.any { !eq(bands[it], s.bands[it]) }) return false
        return eq(bassDb, s.bassDb) && (bassDb == 0f || eq(bassHz, s.bassHz)) && eq(trebleDb, s.trebleDb)
    }

    companion object {
        fun from(o: JSONObject): Preset? {
            val b = o.optJSONArray("bands").floats()
            if (b.size != EqSettings.BANDS) return null
            return Preset(o.s("id"), o.s("name"), o.s("hint"), b, o.f("bass_db", 0f), o.f("bass_hz", 100f), o.f("treble_db", 0f), o.f("treble_hz", 6000f))
        }
    }
}

data class IndexEntry(val name: String, val path: String, val source: String, val label: String, val url: String) {
    companion object {
        fun from(o: JSONObject): IndexEntry? {
            val url = o.s("url").ifEmpty { return null }
            return IndexEntry(o.s("name"), o.s("path"), o.s("source"), o.s("label"), url)
        }
    }
}

class LimiterPlan(val enabled: Boolean, val attackMs: Float, val releaseMs: Float, val ratio: Float, val thresholdDb: Float, val postGainDb: Float)

/** План из Rust: полосы для DynamicsProcessing + кривые для UI. */
class Plan(
    val cutoffs: FloatArray,
    val gains: FloatArray,
    val inputGainL: Float,
    val inputGainR: Float,
    val limiter: LimiterPlan,
    val peakDb: Float,
    val headroomDb: Float,
    val freqs: List<Float>,
    val curveDb: List<Float>,
    val shapeDb: List<Float>,
    val autoeqDb: List<Float>,
) {
    companion object {
        fun from(o: JSONObject): Plan? {
            val b = o.optJSONArray("bands") ?: return null
            if (b.length() == 0) return null
            val lim = o.optJSONObject("limiter") ?: JSONObject()
            return Plan(
                cutoffs = FloatArray(b.length()) { b.optJSONObject(it)?.f("cutoff_hz", 1000f) ?: 1000f },
                gains = FloatArray(b.length()) { b.optJSONObject(it)?.f("gain_db", 0f) ?: 0f },
                inputGainL = o.f("input_gain_l_db", 0f),
                inputGainR = o.f("input_gain_r_db", 0f),
                limiter = LimiterPlan(
                    enabled = lim.optBoolean("enabled", true),
                    attackMs = lim.f("attack_ms", 1f),
                    releaseMs = lim.f("release_ms", 60f),
                    ratio = lim.f("ratio", 10f),
                    thresholdDb = lim.f("threshold_db", -0.5f),
                    postGainDb = lim.f("post_gain_db", 0f),
                ),
                peakDb = o.f("peak_db", 0f),
                headroomDb = o.f("headroom_db", 0f),
                freqs = o.optJSONArray("curve_freqs").floats(),
                curveDb = o.optJSONArray("curve_db").floats(),
                shapeDb = o.optJSONArray("shape_db").floats(),
                autoeqDb = o.optJSONArray("autoeq_db").floats(),
            )
        }
    }
}
