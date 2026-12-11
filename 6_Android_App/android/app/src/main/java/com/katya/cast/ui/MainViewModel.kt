package com.katya.cast.ui

import android.app.Application
import android.media.AudioManager
import android.os.Build
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import com.katya.cast.KatyaApp
import com.katya.cast.core.EngineState
import com.katya.cast.core.Katya
import com.katya.cast.core.Metrics
import com.katya.cast.core.StationConfig
import com.katya.cast.core.str
import com.katya.cast.data.Prefs
import com.katya.cast.net.WifiState
import com.katya.cast.service.StreamController
import com.katya.cast.service.StreamSource
import com.katya.cast.service.StreamState
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject

data class SettingsDraft(
    val model: String = "",
    val voice: String = "shitova.gpu",
    val autoWhisper: Boolean = true,
    val prompt: String = "",
    val mcpJson: String = "[]",
    val memory: String = "",
)

class MainViewModel(app: Application) : AndroidViewModel(app) {
    private val prefs = Prefs(app)
    private val audio = app.getSystemService(AudioManager::class.java)

    private val _engine = MutableStateFlow(Katya.state())
    val engine: StateFlow<EngineState> = _engine.asStateFlow()

    private val _metrics = MutableStateFlow(Metrics.EMPTY)
    val metrics: StateFlow<Metrics> = _metrics.asStateFlow()

    val wifi: StateFlow<WifiState> = KatyaApp.wifi.state
    val stream: StateFlow<StreamState> = StreamController.state

    private val _gain = MutableStateFlow(prefs.gain)
    val gain: StateFlow<Float> = _gain.asStateFlow()
    private val _autoGain = MutableStateFlow(prefs.autoGain)
    val autoGain: StateFlow<Boolean> = _autoGain.asStateFlow()

    private val _source = MutableStateFlow(
        runCatching { StreamSource.valueOf(prefs.source) }.getOrElse {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) StreamSource.SYSTEM else StreamSource.MIC
        },
    )
    val source: StateFlow<StreamSource> = _source.asStateFlow()

    private val _volume = MutableStateFlow(-1)
    val volume: StateFlow<Int> = _volume.asStateFlow()

    private val _discovering = MutableStateFlow(false)
    val discovering: StateFlow<Boolean> = _discovering.asStateFlow()

    private val _mediaVolumeZero = MutableStateFlow(false)
    val mediaVolumeZero: StateFlow<Boolean> = _mediaVolumeZero.asStateFlow()

    // Вкладка «Диалог и Голос»
    private val _askBusy = MutableStateFlow(false)
    val askBusy: StateFlow<Boolean> = _askBusy.asStateFlow()
    private val _askReply = MutableStateFlow("")
    val askReply: StateFlow<String> = _askReply.asStateFlow()
    private val _sayBusy = MutableStateFlow(false)
    val sayBusy: StateFlow<Boolean> = _sayBusy.asStateFlow()
    private val _sayResult = MutableStateFlow("")
    val sayResult: StateFlow<String> = _sayResult.asStateFlow()

    // Вкладка «Настройки, Память и Логи»
    private val _draft = MutableStateFlow(SettingsDraft())
    val draft: StateFlow<SettingsDraft> = _draft.asStateFlow()
    private val _settingsLoaded = MutableStateFlow(false)
    val settingsLoaded: StateFlow<Boolean> = _settingsLoaded.asStateFlow()
    private val _settingsBusy = MutableStateFlow(false)
    val settingsBusy: StateFlow<Boolean> = _settingsBusy.asStateFlow()
    private val _models = MutableStateFlow<List<String>>(emptyList())
    val models: StateFlow<List<String>> = _models.asStateFlow()
    private val _modelsBusy = MutableStateFlow(false)
    val modelsBusy: StateFlow<Boolean> = _modelsBusy.asStateFlow()
    private val _logs = MutableStateFlow("")
    val logs: StateFlow<String> = _logs.asStateFlow()
    private val _logsAuto = MutableStateFlow(prefs.logsAuto)
    val logsAuto: StateFlow<Boolean> = _logsAuto.asStateFlow()

    private val _events = MutableSharedFlow<String>(extraBufferCapacity = 8)
    val events: SharedFlow<String> = _events.asSharedFlow()

    @Volatile private var visible = false
    @Volatile private var settingsTabVisible = false
    private var volumeJob: Job? = null
    private var volumeTouchedAt = 0L
    private val metricsBuf = LongArray(Metrics.LEN)

    val lastSavedIp: String get() = prefs.lastIp

    init {
        Katya.setGain(prefs.gain)
        Katya.setAutoGain(prefs.autoGain)
        viewModelScope.launch {
            while (isActive) {
                pollEngine()
                delay(if (visible) 700 else 3000)
            }
        }
        viewModelScope.launch {
            while (isActive) {
                pollMetrics()
                val fast = visible && (stream.value.running || _engine.value.tone)
                delay(if (fast) 50 else 400)
            }
        }
        viewModelScope.launch {
            while (isActive) {
                if (visible && settingsTabVisible && _logsAuto.value && _engine.value.connected) refreshLogs(silent = true)
                delay(2500)
            }
        }
    }

    fun toast(msg: String) {
        if (msg.isNotBlank()) _events.tryEmit(msg)
    }

    fun setVisible(v: Boolean) {
        visible = v
        Katya.setMonitorActive(v || stream.value.running)
        if (v) viewModelScope.launch { pollEngine() }
    }

    fun setSettingsTabVisible(v: Boolean) {
        settingsTabVisible = v
        if (v && !_settingsLoaded.value) loadSettings()
    }

    private suspend fun pollEngine() {
        val st = withContext(Dispatchers.Default) { Katya.state() }
        val prev = _engine.value
        _engine.value = st
        if (st.connected && st.ip.isNotEmpty() && st.ip != prefs.lastIp) prefs.lastIp = st.ip
        val v = st.status?.volume ?: -1
        if (v >= 0 && System.currentTimeMillis() - volumeTouchedAt > 2000) _volume.value = v
        if (st.connected && !prev.connected && settingsTabVisible && !_settingsLoaded.value) loadSettings()
    }

    private fun pollMetrics() {
        if (Katya.readMetrics(metricsBuf)) _metrics.value = Metrics.from(metricsBuf)
        if (stream.value.running) {
            _mediaVolumeZero.value = try {
                (audio?.getStreamVolume(AudioManager.STREAM_MUSIC) ?: 1) == 0
            } catch (_: Exception) {
                false
            }
        }
    }

    // ------------------------------------------------------------------ подключение

    fun discover() {
        if (_discovering.value) return
        viewModelScope.launch {
            _discovering.value = true
            val r = Katya.discover()
            _discovering.value = false
            if (r.ok) {
                val o = r.obj
                val ip = o?.str("ip").orEmpty()
                if (ip.isNotEmpty()) prefs.lastIp = ip
                val ms = o?.optLong("elapsed_ms") ?: 0
                val ver = o?.optJSONObject("status")?.str("version").orEmpty()
                toast("Станция найдена: $ip ($ver) за $ms мс")
            } else {
                toast(r.error)
            }
            pollEngine()
        }
    }

    fun applyManualTarget(ip: String, http: Int, udp: Int) {
        viewModelScope.launch {
            val r = Katya.setTarget(ip.trim(), http, udp)
            if (r.ok) {
                prefs.lastIp = ip.trim()
                prefs.httpPort = http
                prefs.udpPort = udp
                val o = r.obj
                if (o?.optBoolean("verified") == true) toast("Подключено к ${ip.trim()}")
                else toast("Адрес сохранён, но Катя не отвечает: ${o?.str("error").orEmpty()}")
            } else {
                toast(r.error)
            }
            pollEngine()
        }
    }

    // ------------------------------------------------------------------ звук

    fun setGain(v: Float) {
        val g = v.coerceIn(0.5f, 3.0f)
        _gain.value = g
        Katya.setGain(g)
        prefs.gain = g
    }

    fun setAutoGain(on: Boolean) {
        _autoGain.value = on
        Katya.setAutoGain(on)
        prefs.autoGain = on
    }

    fun setSource(s: StreamSource) {
        _source.value = s
        prefs.source = s.name
    }

    fun testTone() {
        viewModelScope.launch {
            val r = Katya.testTone()
            toast(if (r.ok) "Тестовый аккорд отправлен (0.6 с)" else r.error)
        }
    }

    /** Плавный слайдер с дебаунсом ~120 мс. */
    fun onVolumeChange(v: Int) {
        val pct = v.coerceIn(0, 100)
        _volume.value = pct
        volumeTouchedAt = System.currentTimeMillis()
        volumeJob?.cancel()
        volumeJob = viewModelScope.launch {
            delay(120)
            val r = Katya.api("volume_set", JSONObject().put("percent", pct))
            if (r.ok) {
                val applied = r.obj?.optInt("volume", pct) ?: pct
                _volume.value = applied
            } else {
                toast(r.error)
            }
            volumeTouchedAt = System.currentTimeMillis()
        }
    }

    fun stepVolume(delta: Int) {
        val cur = _volume.value.takeIf { it >= 0 } ?: 50
        onVolumeChange(cur + delta)
    }

    fun stopSpeech() {
        viewModelScope.launch {
            val r = Katya.api("stop")
            if (!r.ok) toast(r.error)
        }
    }

    fun newDialog() {
        viewModelScope.launch {
            val r = Katya.api("clear")
            toast(if (r.ok) "Контекст диалога очищен" else r.error)
            if (r.ok) _askReply.value = ""
        }
    }

    // ------------------------------------------------------------------ диалог

    fun ask(q: String) {
        val query = q.trim()
        if (query.isEmpty() || _askBusy.value) return
        viewModelScope.launch {
            _askBusy.value = true
            _askReply.value = "Думаю и озвучиваю…"
            val r = Katya.api("ask", JSONObject().put("query", query))
            _askReply.value = if (r.ok) r.obj?.str("reply")?.ifEmpty { "Готово" } ?: "Готово" else "⚠ ${r.error}"
            _askBusy.value = false
        }
    }

    fun say(text: String, whisper: Boolean) {
        val t = text.trim()
        if (t.isEmpty() || _sayBusy.value) return
        viewModelScope.launch {
            _sayBusy.value = true
            _sayResult.value = "Озвучиваю…"
            val r = Katya.api("say", JSONObject().put("text", t).put("whisper", whisper))
            _sayResult.value = if (r.ok) "Сказано!" else "⚠ ${r.error}"
            _sayBusy.value = false
        }
    }

    // ------------------------------------------------------------------ настройки / память / логи

    fun loadSettings() {
        if (_settingsBusy.value) return
        viewModelScope.launch {
            _settingsBusy.value = true
            val cfg = Katya.api("config_get")
            val mem = Katya.api("memory_get")
            if (cfg.ok && cfg.obj != null) {
                val c = StationConfig.from(cfg.obj!!)
                _draft.update { it.copy(model = c.model, voice = c.voice.ifEmpty { "shitova.gpu" }, autoWhisper = c.autoWhisper, prompt = c.systemPrompt, mcpJson = c.mcpServersJson) }
                _settingsLoaded.value = true
            } else {
                toast(cfg.error)
            }
            if (mem.ok) {
                val arr = mem.obj?.optJSONArray("facts") ?: JSONArray()
                _draft.update { d -> d.copy(memory = List(arr.length()) { arr.optString(it) }.joinToString("\n")) }
            }
            _settingsBusy.value = false
            loadModels(false)
            refreshLogs(silent = true)
        }
    }

    fun loadModels(refresh: Boolean) {
        if (_modelsBusy.value) return
        viewModelScope.launch {
            _modelsBusy.value = true
            val r = Katya.api("models", JSONObject().put("refresh", refresh))
            if (r.ok) {
                val arr = r.obj?.optJSONArray("models") ?: JSONArray()
                val list = List(arr.length()) { arr.optString(it) }.filter { it.isNotBlank() }
                val cur = _draft.value.model
                _models.value = if (cur.isNotEmpty() && cur !in list) list + cur else list
                val err = r.obj?.str("error").orEmpty()
                if (err.isNotEmpty() && refresh) toast("Список моделей: $err")
                else if (refresh) toast("Моделей: ${list.size}")
            } else {
                toast(r.error)
            }
            _modelsBusy.value = false
        }
    }

    fun updateDraft(f: (SettingsDraft) -> SettingsDraft) = _draft.update(f)

    fun saveConfig() {
        val d = _draft.value
        val mcp = try {
            JSONArray(d.mcpJson.ifBlank { "[]" })
        } catch (e: Exception) {
            toast("Ошибка JSON в поле MCP-серверов: ${e.message}")
            return
        }
        for (i in 0 until mcp.length()) {
            val o = mcp.optJSONObject(i)
            if (o == null || o.str("url").isEmpty()) {
                toast("MCP-сервер #${i + 1}: нужен объект с полем url")
                return
            }
        }
        viewModelScope.launch {
            _settingsBusy.value = true
            val body = JSONObject()
                .put("opencode_model", d.model)
                .put("voice", d.voice)
                .put("system_prompt", d.prompt)
                .put("auto_whisper", d.autoWhisper)
                .put("mcp_servers", mcp)
            val r = Katya.api("config_set", body)
            _settingsBusy.value = false
            toast(if (r.ok) "Настройки сохранены на Станции" else r.error)
        }
    }

    fun saveMemory() {
        val facts = _draft.value.memory.lines().map { it.trim() }.filter { it.isNotEmpty() }
        viewModelScope.launch {
            val r = Katya.api("memory_set", JSONObject().put("facts", JSONArray(facts)))
            if (r.ok) {
                val arr = r.obj?.optJSONArray("facts") ?: JSONArray(facts)
                _draft.update { d -> d.copy(memory = List(arr.length()) { arr.optString(it) }.joinToString("\n")) }
                toast("Память обновлена: ${arr.length()} фактов")
            } else {
                toast(r.error)
            }
        }
    }

    fun refreshLogs(silent: Boolean = false) {
        viewModelScope.launch {
            val r = Katya.api("logs")
            if (r.ok) _logs.value = r.text.ifEmpty { "(лог пуст)" } else if (!silent) toast(r.error)
        }
    }

    fun setLogsAuto(on: Boolean) {
        _logsAuto.value = on
        prefs.logsAuto = on
    }
}
