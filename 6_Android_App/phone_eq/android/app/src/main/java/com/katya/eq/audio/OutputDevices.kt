package com.katya.eq.audio

import android.media.AudioDeviceInfo
import android.media.AudioManager

enum class OutKind { SPEAKER, WIRED, BLUETOOTH, USB }

/** Текущее устройство вывода. `key` — стабильный ключ для привязки профиля (по имени модели). */
data class OutputDevice(val key: String, val label: String, val kind: OutKind) {
    val isHeadphones: Boolean get() = kind != OutKind.SPEAKER

    val kindLabel: String
        get() = when (kind) {
            OutKind.SPEAKER -> "Динамик"
            OutKind.WIRED -> "Проводные"
            OutKind.BLUETOOTH -> "Bluetooth"
            OutKind.USB -> "USB / Type-C"
        }

    companion object {
        val SPEAKER = OutputDevice("speaker", "Динамик телефона", OutKind.SPEAKER)
    }
}

object OutputDevices {
    private val BT = setOf(
        AudioDeviceInfo.TYPE_BLUETOOTH_A2DP,
        AudioDeviceInfo.TYPE_HEARING_AID,
        AudioDeviceInfo.TYPE_BLE_HEADSET,
        AudioDeviceInfo.TYPE_BLE_SPEAKER,
    )
    private val USB = setOf(AudioDeviceInfo.TYPE_USB_HEADSET, AudioDeviceInfo.TYPE_USB_DEVICE)
    private val WIRED = setOf(AudioDeviceInfo.TYPE_WIRED_HEADPHONES, AudioDeviceInfo.TYPE_WIRED_HEADSET)

    /** Куда сейчас идёт музыка: Bluetooth > USB > провод > динамик (так маршрутизирует и сам Android). */
    fun current(am: AudioManager?): OutputDevice {
        val devs = try {
            am?.getDevices(AudioManager.GET_DEVICES_OUTPUTS).orEmpty()
        } catch (_: Exception) {
            emptyArray<AudioDeviceInfo>()
        }
        fun name(d: AudioDeviceInfo) = d.productName?.toString()?.trim().orEmpty()
        devs.firstOrNull { it.type in BT }?.let {
            val n = name(it).ifEmpty { "Bluetooth-наушники" }
            return OutputDevice("bt:$n", n, OutKind.BLUETOOTH)
        }
        devs.firstOrNull { it.type in USB }?.let {
            val n = name(it).ifEmpty { "USB-наушники" }
            return OutputDevice("usb:$n", n, OutKind.USB)
        }
        if (devs.any { it.type in WIRED }) return OutputDevice("wired", "Проводные наушники", OutKind.WIRED)
        return OutputDevice.SPEAKER
    }
}
