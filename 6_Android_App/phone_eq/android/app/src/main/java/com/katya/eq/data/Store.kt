package com.katya.eq.data

import android.content.Context
import com.katya.eq.core.Profile
import org.json.JSONArray
import org.json.JSONObject

/** Локальные настройки: профили, привязки к устройствам, флаг включения, режим. */
class Store(ctx: Context) {
    private val sp = ctx.applicationContext.getSharedPreferences("katya_eq", Context.MODE_PRIVATE)

    var enabled: Boolean
        get() = sp.getBoolean("enabled", false)
        set(v) = sp.edit().putBoolean("enabled", v).apply()

    var mode: String
        get() = sp.getString("mode", "global") ?: "global"
        set(v) = sp.edit().putString("mode", v).apply()

    var defaultProfileId: String
        get() = sp.getString("default_profile", Profile.DEFAULT.id) ?: Profile.DEFAULT.id
        set(v) = sp.edit().putString("default_profile", v).apply()

    fun loadProfiles(): List<Profile> = try {
        val a = JSONArray(sp.getString("profiles", "[]") ?: "[]")
        List(a.length()) { a.optJSONObject(it) }.mapNotNull { Profile.from(it) }.distinctBy { it.id }
    } catch (_: Exception) {
        emptyList()
    }

    fun saveProfiles(list: List<Profile>) {
        sp.edit().putString("profiles", JSONArray(list.map { it.toJson() }).toString()).apply()
    }

    fun loadDeviceMap(): Map<String, String> = try {
        val o = JSONObject(sp.getString("device_map", "{}") ?: "{}")
        o.keys().asSequence().associateWith { o.optString(it) }.filterValues { it.isNotEmpty() }
    } catch (_: Exception) {
        emptyMap()
    }

    fun saveDeviceMap(m: Map<String, String>) {
        val o = JSONObject()
        m.forEach { (k, v) -> o.put(k, v) }
        sp.edit().putString("device_map", o.toString()).apply()
    }
}
