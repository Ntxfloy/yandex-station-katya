package com.katya.cast.ui

import android.app.Application
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import com.katya.cast.core.EqPreset
import com.katya.cast.core.EqSettings
import com.katya.cast.core.EqState
import com.katya.cast.core.Katya
import com.katya.cast.data.Prefs
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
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
import org.json.JSONArray

/**
 * Эквалайзер: UI-состояние меняется мгновенно, а в Rust-ядро уходит только последнее значение
 * (CONFLATED-канал + один потребитель: порядок гарантирован, драг фейдера не засоряет ядро).
 * Ядро само плавно доводит звук до новой кривой — щелчков нет даже при резкой смене пресета.
 */
class EqViewModel(app: Application) : AndroidViewModel(app) {
    private val prefs = Prefs(app)

    private val _state = MutableStateFlow(EqState(settings = EqSettings.parse(prefs.eqJson) ?: EqSettings.FLAT))
    val state: StateFlow<EqState> = _state.asStateFlow()

    private val _builtin = MutableStateFlow<List<EqPreset>>(emptyList())
    val builtin: StateFlow<List<EqPreset>> = _builtin.asStateFlow()

    private val _user = MutableStateFlow(EqPreset.parseUserList(prefs.eqUserPresets))
    val user: StateFlow<List<EqPreset>> = _user.asStateFlow()

    private val _events = MutableSharedFlow<String>(extraBufferCapacity = 8)
    val events: SharedFlow<String> = _events.asSharedFlow()

    private val applyCh = Channel<EqSettings>(Channel.CONFLATED)
    private var persistJob: Job? = null

    init {
        viewModelScope.launch(Dispatchers.Default) {
            val cur = Katya.eq("get")
            if (cur.ok) EqState.from(cur.obj)?.let { _state.value = it } else toast(cur.error)
            val p = Katya.eq("presets")
            if (p.ok) {
                val arr = p.data as? JSONArray ?: JSONArray()
                _builtin.value = List(arr.length()) { arr.optJSONObject(it) }.mapNotNull { it?.let(EqPreset::builtinFrom) }
            }
            for (s in applyCh) {
                val r = Katya.eq("set", s.toJson().toString())
                if (r.ok) {
                    val fresh = EqState.from(r.obj) ?: continue
                    _state.update { now ->
                        // пока ядро считало, пользователь мог уже двинуть дальше — его значения важнее
                        if (now.settings == s) fresh.copy(settings = s) else fresh.copy(settings = now.settings)
                    }
                } else {
                    toast(r.error)
                }
            }
        }
    }

    private fun toast(msg: String) {
        if (msg.isNotBlank()) _events.tryEmit(msg)
    }

    fun update(f: (EqSettings) -> EqSettings) {
        val next = f(_state.value.settings)
        if (next == _state.value.settings) return
        _state.update { it.copy(settings = next) }
        applyCh.trySend(next)
        persistJob?.cancel()
        persistJob = viewModelScope.launch {
            delay(400)
            prefs.eqJson = next.toJson().toString()
        }
    }

    fun setEnabled(on: Boolean) = update { it.copy(enabled = on) }
    fun setBand(i: Int, db: Float) = update { it.withBand(i, db.coerceIn(-12f, 12f)) }
    fun setBass(db: Float) = update { it.copy(bassDb = db.coerceIn(0f, 12f)) }
    fun setBassHz(hz: Float) = update { it.copy(bassHz = hz.coerceIn(40f, 250f)) }
    fun setTreble(db: Float) = update { it.copy(trebleDb = db.coerceIn(-12f, 12f)) }
    fun setHpf(hz: Float) = update { it.copy(hpfHz = if (hz < 10f) 0f else hz.coerceIn(20f, 200f)) }
    fun setVirtualBass(v: Float) = update { it.copy(virtualBass = v.coerceIn(0f, 1f)) }
    fun setPreamp(db: Float) = update { it.copy(preampDb = db.coerceIn(-12f, 6f)) }
    fun setAutoHeadroom(on: Boolean) = update { it.copy(autoHeadroom = on) }

    fun applyPreset(p: EqPreset) {
        update { p.settings.copy(enabled = true) }
        toast("Пресет «${p.name}»")
    }

    fun resetFlat() {
        update { EqSettings.FLAT.copy(enabled = it.enabled) }
    }

    fun saveUserPreset(rawName: String) {
        val name = rawName.trim().take(24)
        if (name.isEmpty()) {
            toast("Введите название пресета")
            return
        }
        val p = EqPreset("user:$name", name, "Ваш пресет", _state.value.settings.copy(enabled = true), builtin = false)
        val list = _user.value.filter { it.name != name } + p
        _user.value = list
        prefs.eqUserPresets = EqPreset.userListJson(list)
        toast("Сохранено: «$name»")
    }

    fun deleteUserPreset(p: EqPreset) {
        if (p.builtin) return
        val list = _user.value.filter { it.id != p.id }
        _user.value = list
        prefs.eqUserPresets = EqPreset.userListJson(list)
        toast("Пресет «${p.name}» удалён")
    }

    override fun onCleared() {
        prefs.eqJson = _state.value.settings.toJson().toString()
        applyCh.close()
        super.onCleared()
    }
}
