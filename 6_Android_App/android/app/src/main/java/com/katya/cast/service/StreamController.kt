package com.katya.cast.service

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update

enum class StreamSource { SYSTEM, MIC }

data class StreamState(
    val running: Boolean = false,
    val starting: Boolean = false,
    val source: StreamSource = StreamSource.SYSTEM,
    val info: String = "",
    val error: String? = null,
)

/** Общее состояние службы трансляции для UI. */
object StreamController {
    private val _state = MutableStateFlow(StreamState())
    val state: StateFlow<StreamState> = _state.asStateFlow()

    fun update(f: (StreamState) -> StreamState) = _state.update(f)
}
