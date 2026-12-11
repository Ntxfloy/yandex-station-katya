//! JNI-мост для `com.katya.cast.core.KatyaCore` (Kotlin `object` с `@JvmStatic external fun`).
//!
//! Правила:
//! * никаких `unwrap()`/`expect()` — каждая ошибка логируется и возвращается в Kotlin как
//!   `{"ok":false,"error":"..."}` или отрицательный код;
//! * все тела обёрнуты в `catch_unwind` (в debug-сборке паника не пересекает FFI-границу);
//! * handle = `Box::into_raw(Box::new(Arc<KatyaEngine>))`; каждый вызов клонирует `Arc` на время работы,
//!   `nativeDestroy` делает `Box::from_raw` + `shutdown()`;
//! * `nativePushAudio` — zero-copy: читаем память DirectByteBuffer напрямую, без аллокаций.

use crate::engine::{err_envelope, ok_envelope, EngineConfig, KatyaEngine, METRICS_LEN};
use jni::objects::{JByteBuffer, JClass, JLongArray, JString};
use jni::sys::{jboolean, jfloat, jint, jlong, jstring};
use jni::JNIEnv;
use serde_json::json;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Once};

static INIT: Once = Once::new();

fn init_runtime() {
    INIT.call_once(|| {
        #[cfg(target_os = "android")]
        {
            android_logger::init_once(android_logger::Config::default().with_max_level(log::LevelFilter::Info).with_tag("KatyaCore"));
        }
        std::panic::set_hook(Box::new(|info| {
            log::error!("Rust panic: {info}");
        }));
    });
}

fn guard<R>(default: R, f: impl FnOnce() -> R) -> R {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(v) => v,
        Err(_) => {
            log::error!("паника перехвачена на JNI-границе");
            default
        }
    }
}

fn engine_from(handle: jlong) -> Option<Arc<KatyaEngine>> {
    if handle == 0 {
        return None;
    }
    let ptr = handle as *const Arc<KatyaEngine>;
    // SAFETY: handle выдан `nativeCreate` (Box::into_raw) и остаётся валидным до `nativeDestroy`.
    // Kotlin-сторона хранит единственный handle в синглтоне на всё время жизни процесса.
    Some(unsafe { Arc::clone(&*ptr) })
}

fn read_jstring(env: &mut JNIEnv, s: &JString) -> Option<String> {
    if s.is_null() {
        return None;
    }
    env.get_string(s).ok().map(|j| j.into())
}

fn new_jstring(env: &mut JNIEnv, s: &str) -> jstring {
    match env.new_string(s) {
        Ok(js) => js.into_raw(),
        Err(e) => {
            log::error!("new_string: {e}");
            std::ptr::null_mut()
        }
    }
}

const NO_ENGINE: &str = "ядро не инициализировано";

fn port(v: jint) -> u16 {
    if (0..=u16::MAX as jint).contains(&v) {
        v as u16
    } else {
        0
    }
}

#[no_mangle]
pub extern "system" fn Java_com_katya_cast_core_KatyaCore_nativeCreate<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, config: JString<'l>) -> jlong {
    init_runtime();
    guard(0, || {
        let raw = read_jstring(&mut env, &config).unwrap_or_default();
        let cfg: EngineConfig = if raw.trim().is_empty() {
            EngineConfig::default()
        } else {
            match serde_json::from_str(&raw) {
                Ok(c) => c,
                Err(e) => {
                    log::warn!("конфиг ядра повреждён ({e}), использую умолчания");
                    EngineConfig::default()
                }
            }
        };
        match KatyaEngine::new(cfg) {
            Ok(eng) => Box::into_raw(Box::new(eng)) as jlong,
            Err(e) => {
                log::error!("не удалось создать KatyaEngine: {e}");
                0
            }
        }
    })
}

#[no_mangle]
pub extern "system" fn Java_com_katya_cast_core_KatyaCore_nativeDestroy<'l>(_env: JNIEnv<'l>, _c: JClass<'l>, handle: jlong) {
    guard((), || {
        if handle == 0 {
            return;
        }
        // SAFETY: тот же указатель, что вернул nativeCreate; Kotlin обнуляет handle до вызова.
        let boxed: Box<Arc<KatyaEngine>> = unsafe { Box::from_raw(handle as *mut Arc<KatyaEngine>) };
        boxed.shutdown();
        drop(boxed);
    })
}

#[no_mangle]
pub extern "system" fn Java_com_katya_cast_core_KatyaCore_nativeGetSocketFd<'l>(_env: JNIEnv<'l>, _c: JClass<'l>, handle: jlong) -> jint {
    guard(-1, || engine_from(handle).map(|e| e.socket_fd()).unwrap_or(-1))
}

#[no_mangle]
pub extern "system" fn Java_com_katya_cast_core_KatyaCore_nativeRecreateSocket<'l>(_env: JNIEnv<'l>, _c: JClass<'l>, handle: jlong) -> jint {
    guard(-1, || match engine_from(handle) {
        Some(e) => e.recreate_socket().unwrap_or_else(|err| {
            log::error!("recreate_socket: {err}");
            -1
        }),
        None => -1,
    })
}

#[no_mangle]
pub extern "system" fn Java_com_katya_cast_core_KatyaCore_nativeSetTarget<'l>(
    mut env: JNIEnv<'l>,
    _c: JClass<'l>,
    handle: jlong,
    ip: JString<'l>,
    http_port: jint,
    udp_port: jint,
) -> jstring {
    let out = guard(err_envelope("internal error"), || {
        let Some(e) = engine_from(handle) else { return err_envelope(NO_ENGINE) };
        let ip = read_jstring(&mut env, &ip).unwrap_or_default();
        match e.set_target_manual(&ip, port(http_port), port(udp_port)) {
            Ok(v) => ok_envelope(v),
            Err(msg) => err_envelope(msg),
        }
    });
    new_jstring(&mut env, &out)
}

#[no_mangle]
pub extern "system" fn Java_com_katya_cast_core_KatyaCore_nativeSetNetwork<'l>(
    mut env: JNIEnv<'l>,
    _c: JClass<'l>,
    handle: jlong,
    interfaces: JString<'l>,
    wifi_connected: jboolean,
) {
    guard((), || {
        let Some(e) = engine_from(handle) else { return };
        let json = read_jstring(&mut env, &interfaces).unwrap_or_default();
        if let Err(msg) = e.set_network(&json, wifi_connected != 0) {
            log::warn!("set_network: {msg}");
        }
    })
}

#[no_mangle]
pub extern "system" fn Java_com_katya_cast_core_KatyaCore_nativeSetMonitorActive<'l>(_env: JNIEnv<'l>, _c: JClass<'l>, handle: jlong, active: jboolean) {
    guard((), || {
        if let Some(e) = engine_from(handle) {
            e.set_monitor_active(active != 0);
        }
    })
}

#[no_mangle]
pub extern "system" fn Java_com_katya_cast_core_KatyaCore_nativeRequestRescan<'l>(_env: JNIEnv<'l>, _c: JClass<'l>, handle: jlong) {
    guard((), || {
        if let Some(e) = engine_from(handle) {
            e.request_rescan();
        }
    })
}

#[no_mangle]
pub extern "system" fn Java_com_katya_cast_core_KatyaCore_nativeDiscover<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, handle: jlong) -> jstring {
    let out = guard(err_envelope("internal error"), || {
        let Some(e) = engine_from(handle) else { return err_envelope(NO_ENGINE) };
        match e.discover_now() {
            Ok(found) => ok_envelope(serde_json::to_value(found).unwrap_or(json!(null))),
            Err(msg) => err_envelope(msg),
        }
    });
    new_jstring(&mut env, &out)
}

#[no_mangle]
pub extern "system" fn Java_com_katya_cast_core_KatyaCore_nativeGetState<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, handle: jlong) -> jstring {
    let out = guard(err_envelope("internal error"), || match engine_from(handle) {
        Some(e) => e.state_json(),
        None => err_envelope(NO_ENGINE),
    });
    new_jstring(&mut env, &out)
}

#[no_mangle]
pub extern "system" fn Java_com_katya_cast_core_KatyaCore_nativeStreamStart<'l>(_env: JNIEnv<'l>, _c: JClass<'l>, handle: jlong) {
    guard((), || {
        if let Some(e) = engine_from(handle) {
            e.stream_start();
        }
    })
}

#[no_mangle]
pub extern "system" fn Java_com_katya_cast_core_KatyaCore_nativeStreamStop<'l>(_env: JNIEnv<'l>, _c: JClass<'l>, handle: jlong) {
    guard((), || {
        if let Some(e) = engine_from(handle) {
            e.stream_stop();
        }
    })
}

/// Горячий путь. `buffer` — один переиспользуемый `ByteBuffer.allocateDirect(...)` из Kotlin.
/// Возврат: число отправленных пакетов (>= 0); -1 нет ядра; -2 буфер не direct; -3 плохой формат.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_katya_cast_core_KatyaCore_nativePushAudio<'l>(
    env: JNIEnv<'l>,
    _c: JClass<'l>,
    handle: jlong,
    buffer: JByteBuffer<'l>,
    len_bytes: jint,
    is_float: jboolean,
    src_rate: jint,
    src_ch: jint,
) -> jint {
    guard(-1, || {
        let Some(e) = engine_from(handle) else { return -1 };
        if len_bytes <= 0 || buffer.is_null() {
            return 0;
        }
        let ptr = match env.get_direct_buffer_address(&buffer) {
            Ok(p) if !p.is_null() => p,
            _ => return -2,
        };
        let cap = env.get_direct_buffer_capacity(&buffer).unwrap_or(0);
        let n = (len_bytes as usize).min(cap);
        if n == 0 {
            return 0;
        }
        // SAFETY: память DirectByteBuffer валидна на `cap` байт, пока Java держит ссылку на буфер
        // (она жива как минимум до возврата из этого вызова). Только чтение, n <= cap.
        let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, n) };
        let rate = if src_rate > 0 { src_rate as u32 } else { 0 };
        let ch = if src_ch > 0 { src_ch as usize } else { 0 };
        e.push_audio(bytes, is_float != 0, rate, ch)
    })
}

#[no_mangle]
pub extern "system" fn Java_com_katya_cast_core_KatyaCore_nativeReadMetrics<'l>(env: JNIEnv<'l>, _c: JClass<'l>, handle: jlong, out: JLongArray<'l>) -> jint {
    guard(-1, || {
        let Some(e) = engine_from(handle) else { return -1 };
        if out.is_null() {
            return -2;
        }
        let mut buf = [0i64; METRICS_LEN];
        let n = e.read_metrics(&mut buf);
        let len = env.get_array_length(&out).unwrap_or(0).max(0) as usize;
        let m = n.min(len);
        match env.set_long_array_region(&out, 0, &buf[..m]) {
            Ok(()) => m as jint,
            Err(err) => {
                log::warn!("set_long_array_region: {err}");
                -3
            }
        }
    })
}

#[no_mangle]
pub extern "system" fn Java_com_katya_cast_core_KatyaCore_nativeSetGain<'l>(_env: JNIEnv<'l>, _c: JClass<'l>, handle: jlong, gain: jfloat) -> jfloat {
    guard(1.0, || engine_from(handle).map(|e| e.set_gain(gain as f64) as jfloat).unwrap_or(1.0))
}

#[no_mangle]
pub extern "system" fn Java_com_katya_cast_core_KatyaCore_nativeSetAutoGain<'l>(_env: JNIEnv<'l>, _c: JClass<'l>, handle: jlong, enabled: jboolean) {
    guard((), || {
        if let Some(e) = engine_from(handle) {
            e.set_auto_gain(enabled != 0);
        }
    })
}

#[no_mangle]
pub extern "system" fn Java_com_katya_cast_core_KatyaCore_nativeTestTone<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, handle: jlong) -> jstring {
    let out = guard(err_envelope("internal error"), || {
        let Some(e) = engine_from(handle) else { return err_envelope(NO_ENGINE) };
        match e.play_test_tone() {
            Ok(()) => ok_envelope(json!({ "started": true })),
            Err(msg) => err_envelope(msg),
        }
    });
    new_jstring(&mut env, &out)
}

/// Эквалайзер: `method` = get | set | preview | presets, `arg` = JSON EqSettings.
#[no_mangle]
pub extern "system" fn Java_com_katya_cast_core_KatyaCore_nativeEq<'l>(
    mut env: JNIEnv<'l>,
    _c: JClass<'l>,
    handle: jlong,
    method: JString<'l>,
    arg: JString<'l>,
) -> jstring {
    let out = guard(err_envelope("internal error"), || {
        let Some(e) = engine_from(handle) else { return err_envelope(NO_ENGINE) };
        let m = read_jstring(&mut env, &method).unwrap_or_default();
        let a = read_jstring(&mut env, &arg).unwrap_or_default();
        e.eq_dispatch(&m, &a)
    });
    new_jstring(&mut env, &out)
}

#[no_mangle]
pub extern "system" fn Java_com_katya_cast_core_KatyaCore_nativeApi<'l>(
    mut env: JNIEnv<'l>,
    _c: JClass<'l>,
    handle: jlong,
    method: JString<'l>,
    arg: JString<'l>,
) -> jstring {
    let out = guard(err_envelope("internal error"), || {
        let Some(e) = engine_from(handle) else { return err_envelope(NO_ENGINE) };
        let m = read_jstring(&mut env, &method).unwrap_or_default();
        let a = read_jstring(&mut env, &arg).unwrap_or_default();
        e.api_dispatch(&m, &a)
    });
    new_jstring(&mut env, &out)
}
