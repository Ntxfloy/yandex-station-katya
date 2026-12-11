package com.katya.eq

import android.content.Context
import android.content.Intent
import android.media.AudioManager
import android.media.audiofx.AudioEffect
import com.katya.eq.audio.EffectEngine
import com.katya.eq.audio.EngineStatus
import com.katya.eq.audio.OutputDevice
import com.katya.eq.audio.OutputDevices
import com.katya.eq.core.AutoEqProfile
import com.katya.eq.core.EqCore
import com.katya.eq.core.EqSettings
import com.katya.eq.core.Plan
import com.katya.eq.core.Preset
import com.katya.eq.core.Profile
import com.katya.eq.data.Store
import com.katya.eq.service.EqService
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/**
 * Единое состояние приложения (живёт всё время жизни процесса): профили, привязки к наушникам,
 * текущее устройство вывода и системный эффект. Любое изменение -> Rust считает план ->
 * план применяется к DynamicsProcessing. Применение идёт через CONFLATED-канал: драг фейдера не
 * засыпает аудио-фреймворк, а последнее значение всегда доходит.
 */
object EqRuntime {
    const val MODE_GLOBAL = "global"
    const val MODE_SESSIONS = "sessions"
    const val DP_BANDS = 64

    data class State(
        val ready: Boolean = false,
        val enabled: Boolean = false,
        val mode: String = MODE_GLOBAL,
        val profiles: List<Profile> = listOf(Profile.DEFAULT),
        val defaultId: String = Profile.DEFAULT.id,
        val deviceMap: Map<String, String> = emptyMap(),
        val device: OutputDevice = OutputDevice.SPEAKER,
        val plan: Plan? = null,
        val presets: List<Preset> = emptyList(),
        val engine: EngineStatus = EngineStatus(),
        val sessions: Map<Int, String> = emptyMap(),
        val coreError: String? = null,
    ) {
        val activeId: String get() = deviceMap[device.key]?.takeIf { id -> profiles.any { it.id == id } } ?: defaultId
        val active: Profile get() = profiles.firstOrNull { it.id == activeId } ?: profiles.firstOrNull() ?: Profile.DEFAULT
        val boundToDevice: Boolean get() = deviceMap[device.key]?.let { id -> profiles.any { it.id == id } } == true
        val activePreset: Preset? get() = presets.firstOrNull { it.matches(active.settings) }
    }

    private lateinit var app: Context
    private lateinit var store: Store
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val applyCh = Channel<Unit>(Channel.CONFLATED)
    private val engine = EffectEngine { request() }
    private var saveJob: Job? = null

    private val _state = MutableStateFlow(State())
    val state: StateFlow<State> = _state.asStateFlow()

    private val _events = MutableSharedFlow<String>(extraBufferCapacity = 8)
    val events: SharedFlow<String> = _events.asSharedFlow()

    @Synchronized
    fun init(ctx: Context) {
        if (::app.isInitialized) return
        app = ctx.applicationContext
        store = Store(app)
        var profiles = store.loadProfiles()
        if (profiles.isEmpty()) profiles = listOf(Profile.DEFAULT)
        val defaultId = store.defaultProfileId.takeIf { id -> profiles.any { it.id == id } } ?: profiles.first().id
        _state.value = State(
            ready = true,
            enabled = store.enabled,
            mode = store.mode,
            profiles = profiles,
            defaultId = defaultId,
            deviceMap = store.loadDeviceMap(),
            device = OutputDevices.current(app.getSystemService(AudioManager::class.java)),
            coreError = EqCore.loadError,
        )
        scope.launch {
            _state.update { it.copy(presets = EqCore.presets(), coreError = EqCore.loadError) }
            for (u in applyCh) applyNow()
        }
        request()
    }

    fun toast(msg: String) {
        if (msg.isNotBlank()) _events.tryEmit(msg)
    }

    fun request() {
        applyCh.trySend(Unit)
    }

    private fun applyNow() {
        val st = _state.value
        val p = st.active
        val plan = EqCore.plan(p.settings, p.autoEq?.points, DP_BANDS)
        if (plan == null) {
            _state.update { it.copy(plan = null, coreError = EqCore.loadError ?: "Ядро не посчитало план") }
            return
        }
        if (st.enabled) {
            val target = if (st.mode == MODE_SESSIONS) st.sessions.keys else setOf(0)
            engine.apply(plan, target)
        } else {
            engine.releaseAll()
        }
        _state.update { it.copy(plan = plan, engine = engine.status()) }
    }

    private fun persistSoon() {
        saveJob?.cancel()
        saveJob = scope.launch {
            delay(400)
            persistNow()
        }
    }

    private fun persistNow() {
        val st = _state.value
        store.saveProfiles(st.profiles)
        store.saveDeviceMap(st.deviceMap)
        store.defaultProfileId = st.defaultId
    }

    // ------------------------------------------------------------------ вкл/выкл, режим

    fun setEnabled(on: Boolean) {
        store.enabled = on
        _state.update { it.copy(enabled = on) }
        if (on) EqService.start(app) else EqService.stop(app)
        request()
    }

    fun setMode(mode: String) {
        val m = if (mode == MODE_SESSIONS) MODE_SESSIONS else MODE_GLOBAL
        store.mode = m
        _state.update { it.copy(mode = m) }
        request()
    }

    // ------------------------------------------------------------------ настройки активного профиля

    private fun updateProfile(id: String, f: (Profile) -> Profile) {
        var changed = false
        _state.update { st ->
            val list = st.profiles.map { p -> if (p.id == id) f(p).also { n -> changed = n != p } else p }
            st.copy(profiles = list)
        }
        if (changed) {
            persistSoon()
            request()
        }
    }

    fun updateSettings(f: (EqSettings) -> EqSettings) {
        val id = _state.value.activeId
        updateProfile(id) { it.copy(settings = f(it.settings)) }
    }

    fun applyPreset(p: Preset) {
        updateSettings { p.applyTo(it) }
        toast("Пресет «${p.name}»")
    }

    fun resetTone() {
        updateSettings { EqSettings(autoeqStrength = it.autoeqStrength, balance = it.balance, limiter = it.limiter, autoHeadroom = it.autoHeadroom) }
    }

    fun setAutoEq(ae: AutoEqProfile?) {
        val id = _state.value.activeId
        updateProfile(id) { it.copy(autoEq = ae, settings = if (ae != null) it.settings.copy(autoeqStrength = 1f) else it.settings) }
        toast(if (ae != null) "AutoEq: ${ae.name}" else "Коррекция AutoEq убрана")
    }

    // ------------------------------------------------------------------ профили и устройства

    fun refreshDevice() {
        if (!::app.isInitialized) return
        val dev = OutputDevices.current(app.getSystemService(AudioManager::class.java))
        val prev = _state.value
        if (dev == prev.device) return
        _state.update { it.copy(device = dev) }
        val now = _state.value
        if (now.activeId != prev.activeId) toast("${dev.label}: профиль «${now.active.name}»")
        request()
    }

    /** Сделать профиль активным для текущего устройства вывода (запоминается). */
    fun selectProfile(id: String) {
        _state.update { st -> st.copy(deviceMap = st.deviceMap + (st.device.key to id)) }
        persistSoon()
        request()
    }

    fun unbindDevice() {
        _state.update { st -> st.copy(deviceMap = st.deviceMap - st.device.key) }
        persistSoon()
        request()
    }

    fun setDefaultProfile(id: String) {
        _state.update { it.copy(defaultId = id) }
        persistSoon()
        request()
    }

    /** Новый профиль-копия текущего; сразу активен для текущего устройства. */
    fun createProfile(rawName: String): Profile {
        val st = _state.value
        val name = rawName.trim().take(32).ifEmpty { st.device.label }
        val p = st.active.copy(id = "p${System.currentTimeMillis()}", name = name)
        _state.update { it.copy(profiles = it.profiles + p, deviceMap = it.deviceMap + (it.device.key to p.id)) }
        persistSoon()
        request()
        toast("Профиль «$name» для «${st.device.label}»")
        return p
    }

    fun renameProfile(id: String, rawName: String) {
        val name = rawName.trim().take(32)
        if (name.isEmpty()) return
        updateProfile(id) { it.copy(name = name) }
    }

    fun deleteProfile(id: String) {
        val st = _state.value
        if (st.profiles.size <= 1) {
            toast("Последний профиль удалить нельзя")
            return
        }
        val victim = st.profiles.firstOrNull { it.id == id } ?: return
        _state.update { s ->
            val rest = s.profiles.filter { it.id != id }
            s.copy(
                profiles = rest,
                defaultId = if (s.defaultId == id) rest.first().id else s.defaultId,
                deviceMap = s.deviceMap.filterValues { it != id },
            )
        }
        persistSoon()
        request()
        toast("Профиль «${victim.name}» удалён")
    }

    // ------------------------------------------------------------------ сессии плееров (режим «По приложениям»)

    fun handleSessionIntent(intent: Intent?) {
        if (intent == null || !::app.isInitialized) return
        val session = intent.getIntExtra(AudioEffect.EXTRA_AUDIO_SESSION, AudioManager.ERROR)
        if (session == AudioManager.ERROR || session == 0) return
        val pkg = intent.getStringExtra(AudioEffect.EXTRA_PACKAGE_NAME).orEmpty()
        when (intent.action) {
            AudioEffect.ACTION_OPEN_AUDIO_EFFECT_CONTROL_SESSION -> _state.update { it.copy(sessions = it.sessions + (session to pkg)) }
            AudioEffect.ACTION_CLOSE_AUDIO_EFFECT_CONTROL_SESSION -> _state.update { it.copy(sessions = it.sessions - session) }
            else -> return
        }
        if (_state.value.mode == MODE_SESSIONS) request()
    }

    fun flush() {
        if (::app.isInitialized) persistNow()
    }
}
