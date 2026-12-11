//! # katya_eq — ядро системного эквалайзера для наушников (Katya EQ)
//!
//! Вся «голова» эквалайзера — здесь, в Rust:
//!
//! * [`curve`]   — математика АЧХ: 10 полос, шельфы баса/верхов (аналоговые RBJ-прототипы),
//!   коррекция AutoEq, авто-запас, баланс, лимитер и план полос для Android `DynamicsProcessing`.
//! * [`autoeq`]  — индекс AutoEq (тысячи наушников), поиск, парсинг GraphicEQ / ParametricEQ.
//! * [`presets`] — встроенные пресеты под наушники.
//! * [`api`]     — единый JSON-диспетчер для Kotlin.
//! * `jni_bridge` — `com.katya.eq.core.EqCore.nativeCall`.
//!
//! Сам звук обрабатывает системный аудио-эффект Android (`DynamicsProcessing` на глобальном
//! миксе): без root сторонний код не может встроиться в микшер, зато эффект работает
//! без задержки, для всех приложений и для Bluetooth. Rust считает, что именно ему применить.

pub mod api;
pub mod autoeq;
pub mod curve;
pub mod presets;

mod jni_bridge;
