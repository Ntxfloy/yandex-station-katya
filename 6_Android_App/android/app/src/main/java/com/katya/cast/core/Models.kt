package com.katya.cast.core

import org.json.JSONArray
import org.json.JSONObject

/** `optString` без сюрприза "null" для JSON null. */
fun JSONObject.str(key: String, def: String = ""): String =
    if (!has(key) || isNull(key)) def else optString(key, def)

data class PcAudioInfo(
    val port: Int = 0,
    val active: Boolean = false,
    val ducking: Boolean = false,
    val packets: Long = 0,
    val sender: String = "",
) {
    companion object {
        fun from(o: JSONObject?): PcAudioInfo = if (o == null) PcAudioInfo() else PcAudioInfo(
            port = o.optInt("port"),
            active = o.optBoolean("active"),
            ducking = o.optBoolean("ducking"),
            packets = o.optLong("packets"),
            sender = o.str("sender"),
        )
    }
}

/** Зеркало `GET /api/status` (web_ui.go). */
data class StationStatus(
    val version: String = "",
    val model: String = "",
    val voice: String = "",
    val autoWhisper: Boolean = false,
    val volume: Int = -1,
    val micMuted: Boolean = false,
    val aliceState: String = "",
    val vqeAec: Boolean = false,
    val vqeRms: Int = 0,
    val vqeGain: Double = 0.0,
    val memAvailMb: Int = 0,
    val swapFreeMb: Int = 0,
    val mcpTools: Int = 0,
    val pcAudio: PcAudioInfo = PcAudioInfo(),
    val factsCount: Int = 0,
    val time: String = "",
) {
    companion object {
        fun from(o: JSONObject?): StationStatus? = o?.let {
            StationStatus(
                version = it.str("version"),
                model = it.str("model"),
                voice = it.str("voice"),
                autoWhisper = it.optBoolean("auto_whisper"),
                volume = it.optInt("volume", -1),
                micMuted = it.optBoolean("mic_muted"),
                aliceState = it.str("alice_state"),
                vqeAec = it.optBoolean("vqe_aec"),
                vqeRms = it.optInt("vqe_rms"),
                vqeGain = it.optDouble("vqe_gain", 0.0),
                memAvailMb = it.optInt("mem_avail_mb"),
                swapFreeMb = it.optInt("swap_free_mb"),
                mcpTools = it.optInt("mcp_tools"),
                pcAudio = PcAudioInfo.from(it.optJSONObject("pc_audio")),
                factsCount = it.optInt("facts_count"),
                time = it.str("time"),
            )
        }
    }
}

enum class ConnState {
    IDLE, SEARCHING, CONNECTED, LOST, NO_NETWORK;

    companion object {
        fun of(s: String): ConnState = when (s) {
            "searching" -> SEARCHING
            "connected" -> CONNECTED
            "lost" -> LOST
            "no_network" -> NO_NETWORK
            else -> IDLE
        }
    }
}

/** Снимок `KatyaEngine::state_json()`. */
data class EngineState(
    val conn: ConnState = ConnState.IDLE,
    val ip: String = "",
    val httpPort: Int = 8088,
    val udpPort: Int = 17788,
    val failures: Int = 0,
    val scanning: Boolean = false,
    val lastError: String = "",
    val lastScanMs: Long = 0,
    val status: StationStatus? = null,
    val statusAgeMs: Long = 0,
    val streaming: Boolean = false,
    val tone: Boolean = false,
    val silent: Boolean = false,
    val packetsSent: Long = 0,
    val wifi: Boolean = false,
    val interfaces: List<String> = emptyList(),
    val gain: Double = 1.0,
    val autoGain: Boolean = false,
) {
    val connected: Boolean get() = conn == ConnState.CONNECTED

    companion object {
        val EMPTY = EngineState()

        fun parse(json: String?): EngineState {
            if (json.isNullOrBlank()) return EMPTY
            return try {
                val o = JSONObject(json)
                if (o.has("ok") && !o.optBoolean("ok")) return EMPTY.copy(lastError = o.str("error"))
                val ifs = o.optJSONArray("interfaces") ?: JSONArray()
                EngineState(
                    conn = ConnState.of(o.str("conn")),
                    ip = o.str("ip"),
                    httpPort = o.optInt("http_port", 8088),
                    udpPort = o.optInt("udp_port", 17788),
                    failures = o.optInt("failures"),
                    scanning = o.optBoolean("scanning"),
                    lastError = o.str("last_error"),
                    lastScanMs = o.optLong("last_scan_ms"),
                    status = StationStatus.from(o.optJSONObject("status")),
                    statusAgeMs = o.optLong("status_age_ms"),
                    streaming = o.optBoolean("streaming"),
                    tone = o.optBoolean("tone"),
                    silent = o.optBoolean("silent"),
                    packetsSent = o.optLong("packets_sent"),
                    wifi = o.optBoolean("wifi"),
                    interfaces = List(ifs.length()) { ifs.optString(it) },
                    gain = o.optDouble("gain", 1.0),
                    autoGain = o.optBoolean("auto_gain"),
                )
            } catch (e: Exception) {
                EMPTY.copy(lastError = "state: ${e.message}")
            }
        }
    }
}

/** Метрики из Rust-атомиков (индексы = `engine::metric` в Rust). */
data class Metrics(
    val packetsSent: Long = 0,
    val dropped: Long = 0,
    val gated: Long = 0,
    val framesIn: Long = 0,
    val inPeak: Float = 0f,
    val outPeak: Float = 0f,
    val gain: Float = 1f,
    val silent: Boolean = false,
    val streaming: Boolean = false,
    val tone: Boolean = false,
    val sendErrors: Long = 0,
    val lastErrno: Long = 0,
    val autoGain: Boolean = false,
) {
    companion object {
        const val LEN = 16
        val EMPTY = Metrics()

        fun from(a: LongArray): Metrics = Metrics(
            packetsSent = a[0],
            dropped = a[1],
            gated = a[2],
            framesIn = a[3],
            inPeak = a[4] / 1_000_000f,
            outPeak = a[5] / 1_000_000f,
            gain = a[6] / 1000f,
            silent = a[7] != 0L,
            streaming = a[8] != 0L,
            tone = a[9] != 0L,
            sendErrors = a[11],
            lastErrno = a[14],
            autoGain = a[15] != 0L,
        )
    }
}

/** Результат вызова ядра (распакованный JSON-конверт). */
class ApiResult(val ok: Boolean, val data: Any?, val error: String) {
    val obj: JSONObject? get() = data as? JSONObject
    val text: String get() = (data as? String) ?: ""

    companion object {
        fun fail(msg: String) = ApiResult(false, null, msg)

        fun parse(s: String?): ApiResult {
            if (s == null) return fail("Нет ответа от ядра")
            return try {
                val o = JSONObject(s)
                if (o.optBoolean("ok")) ApiResult(true, o.opt("data"), "") else fail(o.str("error", "Ошибка"))
            } catch (e: Exception) {
                fail("Некорректный ответ ядра: ${e.message}")
            }
        }
    }
}

/** Настройки ассистента из `GET /api/config` (без секретов). */
data class StationConfig(
    val model: String = "",
    val voice: String = "",
    val systemPrompt: String = "",
    val autoWhisper: Boolean = false,
    val mcpServersJson: String = "[]",
) {
    companion object {
        fun from(o: JSONObject): StationConfig {
            val arr = o.optJSONArray("mcp_servers") ?: JSONArray()
            val pretty = try { arr.toString(2) } catch (e: Exception) { "[]" }
            return StationConfig(
                model = o.str("opencode_model"),
                voice = o.str("voice"),
                systemPrompt = o.str("system_prompt"),
                autoWhisper = o.optBoolean("auto_whisper"),
                mcpServersJson = pretty,
            )
        }
    }
}
