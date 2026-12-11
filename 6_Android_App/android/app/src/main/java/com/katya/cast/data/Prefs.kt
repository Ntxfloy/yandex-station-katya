package com.katya.cast.data

import android.content.Context

/** Локальные настройки приложения (никаких секретов Станции здесь не хранится). */
class Prefs(ctx: Context) {
    private val sp = ctx.applicationContext.getSharedPreferences("katya_cast", Context.MODE_PRIVATE)

    var lastIp: String
        get() = sp.getString("last_ip", "") ?: ""
        set(v) = sp.edit().putString("last_ip", v).apply()

    var httpPort: Int
        get() = sp.getInt("http_port", 8088)
        set(v) = sp.edit().putInt("http_port", v).apply()

    var udpPort: Int
        get() = sp.getInt("udp_port", 17788)
        set(v) = sp.edit().putInt("udp_port", v).apply()

    var gain: Float
        get() = sp.getFloat("gain", 1.0f)
        set(v) = sp.edit().putFloat("gain", v).apply()

    var autoGain: Boolean
        get() = sp.getBoolean("auto_gain", false)
        set(v) = sp.edit().putBoolean("auto_gain", v).apply()

    var source: String
        get() = sp.getString("source", "") ?: ""
        set(v) = sp.edit().putString("source", v).apply()

    /** Текущие настройки эквалайзера (JSON `EqSettings`). */
    var eqJson: String
        get() = sp.getString("eq", "") ?: ""
        set(v) = sp.edit().putString("eq", v).apply()

    /** Пользовательские пресеты: JSON-массив `{name, settings}`. */
    var eqUserPresets: String
        get() = sp.getString("eq_user_presets", "[]") ?: "[]"
        set(v) = sp.edit().putString("eq_user_presets", v).apply()

    var logsAuto: Boolean
        get() = sp.getBoolean("logs_auto", true)
        set(v) = sp.edit().putBoolean("logs_auto", v).apply()
}
