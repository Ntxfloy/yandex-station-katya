//! # katya_core
//!
//! Ядро приложения **Katya Cast & Control** для рутованной Яндекс Станции Лайт с ассистентом «Катя».
//!
//! * [`protocol`]  — бинарный протокол `KAST` (UDP :17788, 968 байт, 48 кГц stereo S16_LE), тестовый аккорд.
//! * [`dsp`]       — Hi-Fi тракт: прозрачный лимитер, гейн, медленный RMS-автоуровень, ресемплер, детектор тишины.
//! * [`eq`]        — эквалайзер: 10 полос, бас-буст, верха, защита динамика, виртуальный бас, пресеты.
//! * [`pipeline`]  — zero-allocation конвейер «сырые байты AudioRecord -> готовые KAST-пакеты».
//! * [`streamer`]  — UDP-передатчик (DSCP EF / WMM Voice), горячая смена IP, raw fd для `Network.bindSocket`.
//! * [`http`]      — минимальный HTTP/1.1 клиент на `std::net::TcpStream` (без TLS, без C-зависимостей).
//! * [`api`]       — типизированный клиент всех эндпоинтов `web_ui.go` (:8088).
//! * [`discovery`] — многоуровневый турбо-поиск Станции в любой приватной подсети.
//! * [`engine`]    — `KatyaEngine`: владеет всем, self-healing монитор, метрики.
//! * `jni_bridge`  — безопасный JNI-слой для Kotlin (`com.katya.cast.core.KatyaCore`).

pub mod api;
pub mod discovery;
pub mod dsp;
pub mod engine;
pub mod eq;
pub mod http;
pub mod pipeline;
pub mod protocol;
pub mod streamer;

mod jni_bridge;

pub use engine::{EngineConfig, KatyaEngine};
