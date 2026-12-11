package com.katya.eq.core

import android.util.Log
import org.json.JSONArray
import org.json.JSONObject

/** Результат вызова Rust-ядра (распакованный JSON-конверт). */
class CoreResult(val ok: Boolean, val data: Any?, val error: String) {
    val obj: JSONObject? get() = data as? JSONObject
    val arr: JSONArray? get() = data as? JSONArray

    companion object {
        fun fail(msg: String) = CoreResult(false, null, msg)
    }
}

/**
 * Ядро на Rust (`phone_eq/rust_core` -> libkatya_eq.so): математика АЧХ, AutoEq, пресеты, план полос.
 * Единственная точка входа: `nativeCall(method, json)`.
 */
object EqCore {
    private const val TAG = "EqCore"

    @Volatile
    var loadError: String? = null
        private set

    private val loaded: Boolean = try {
        System.loadLibrary("katya_eq")
        true
    } catch (t: Throwable) {
        loadError = "Не загружена libkatya_eq.so (${t.javaClass.simpleName}) — соберите через build_phone_eq.ps1"
        Log.e(TAG, "loadLibrary failed", t)
        false
    }

    @JvmStatic
    private external fun nativeCall(method: String, argJson: String): String?

    fun call(method: String, arg: JSONObject = JSONObject()): CoreResult {
        if (!loaded) return CoreResult.fail(loadError ?: "Ядро не загружено")
        val raw = try {
            nativeCall(method, arg.toString())
        } catch (t: Throwable) {
            Log.e(TAG, "nativeCall($method) failed", t)
            return CoreResult.fail("Ошибка ядра: ${t.message}")
        } ?: return CoreResult.fail("Нет ответа от ядра")
        return try {
            val o = JSONObject(raw)
            if (o.optBoolean("ok")) CoreResult(true, o.opt("data"), "") else CoreResult.fail(o.optString("error", "Ошибка"))
        } catch (e: Exception) {
            CoreResult.fail("Некорректный ответ ядра: ${e.message}")
        }
    }

    // ------------------------------------------------------------- типизированные обёртки

    fun plan(settings: EqSettings, autoEq: List<Pair<Float, Float>>?, dpBands: Int, curvePoints: Int = 128): Plan? {
        val arg = JSONObject()
            .put("settings", settings.toJson())
            .put("autoeq", pointsJson(autoEq.orEmpty()))
            .put("dp_bands", dpBands)
            .put("curve_points", curvePoints)
        val r = call("plan", arg)
        return r.obj?.let(Plan::from)
    }

    fun presets(): List<Preset> {
        val a = call("presets").arr ?: return emptyList()
        return List(a.length()) { a.optJSONObject(it) }.mapNotNull { it?.let(Preset::from) }
    }

    fun indexLoad(text: String): CoreResult = call("index_load", JSONObject().put("text", text))

    fun indexSize(): Int = call("index_size").obj?.optInt("count") ?: 0

    fun search(query: String, limit: Int = 40): List<IndexEntry> {
        val a = call("index_search", JSONObject().put("query", query).put("limit", limit)).arr ?: return emptyList()
        return List(a.length()) { a.optJSONObject(it) }.mapNotNull { it?.let(IndexEntry::from) }
    }

    /** GraphicEQ / ParametricEQ -> точки коррекции. */
    fun parseProfile(text: String): Result<List<Pair<Float, Float>>> {
        val r = call("parse_profile", JSONObject().put("text", text))
        val o = r.obj ?: return Result.failure(IllegalArgumentException(r.error))
        val pts = o.optJSONArray("points") ?: JSONArray()
        return Result.success(List(pts.length()) {
            val p = pts.optJSONArray(it)
            (p?.optDouble(0, 1000.0)?.toFloat() ?: 1000f) to (p?.optDouble(1, 0.0)?.toFloat() ?: 0f)
        })
    }

    fun pointsJson(points: List<Pair<Float, Float>>): JSONArray =
        JSONArray(points.map { JSONArray().put(it.first.toDouble()).put(it.second.toDouble()) })
}
