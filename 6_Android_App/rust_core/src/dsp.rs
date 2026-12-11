//! Чистый Hi-Fi аудио-тракт (порт обновлённого `1_PC_Audio_Cast/main.go`):
//!
//! * [`transparent_limit`] — 100% линейно `y = x` при `|x| <= 0.96`, мягкий `tanh` только выше.
//! * [`DspParams`] — статический гейн (0.25..4.0) и флаг автоуровня в атомиках (меняются на лету).
//! * [`RmsLeveler`] — медленный broadcast RMS-автоуровень (окно 200 мс, релиз ~2.5 с).
//! * [`LinearResampler`] — линейный ресемплер X Гц -> 48 кГц с сохранением фазы между буферами.
//! * [`SilenceGate`] — пауза отправки после > 1.0 с тишины (Станция закроет `aplay` через 1.5 с).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub const OUTPUT_RATE: u32 = 48_000;

/// Граница строго линейной зоны лимитера.
pub const LIMIT_KNEE: f64 = 0.96;
/// Асимптота лимитера. В Go это 1.0, но в f64 `tanh(>19) == 1.0`, и на очень громких пиках
/// выход касался бы ровно 1.0. 0.9999 (-0.0009 дБ) гарантирует `|y| < 1` и ноль цифрового клиппинга.
pub const LIMIT_CEILING: f64 = 0.9999;

pub const MIN_GAIN: f64 = 0.25;
pub const MAX_GAIN: f64 = 4.0;
pub const DEFAULT_GAIN: f64 = 1.0;

/// Порог тишины по пику пакета.
pub const SILENCE_PEAK: f64 = 0.0005;
/// Сколько тишины ещё отправляем (1.0 с @ 48 кГц), после — пауза UDP.
pub const SILENCE_HOLD_FRAMES: u64 = 48_000;

/// Окно RMS-автоуровня: 200 мс @ 48 кГц.
pub const RMS_WINDOW_FRAMES: u32 = 9_600;
pub const AUTO_TARGET_RMS: f64 = 0.22;
pub const AUTO_MIN_GAIN: f64 = 1.0;
pub const AUTO_MAX_GAIN: f64 = 8.0;
pub const AUTO_RMS_FLOOR: f64 = 0.002;
/// Атака (трек стал громче): 25% за окно.
pub const AUTO_ATTACK: f64 = 0.25;
/// Релиз: 8% за окно 200 мс -> постоянная времени ~2.5 с.
pub const AUTO_RELEASE: f64 = 0.08;

/// Сглаживание смены статического гейна на лету (~10 мс), чтобы ползунок не щёлкал.
pub const GAIN_SMOOTHING: f64 = 0.002;

pub const MIN_INPUT_RATE: u32 = 8_000;
pub const MAX_INPUT_RATE: u32 = 192_000;

/// Прозрачный лимитер: бит-в-бит `y = x` при `|x| <= 0.96` (0% THD, ровная АЧХ),
/// C¹-гладкое `tanh`-скругление только для экстремальных пиков. NaN -> 0.
#[inline]
pub fn transparent_limit(x: f64) -> f64 {
    const HEAD: f64 = LIMIT_CEILING - LIMIT_KNEE;
    if x > LIMIT_KNEE {
        LIMIT_KNEE + HEAD * ((x - LIMIT_KNEE) / HEAD).tanh()
    } else if x < -LIMIT_KNEE {
        -LIMIT_KNEE - HEAD * ((-x - LIMIT_KNEE) / HEAD).tanh()
    } else if x.is_nan() {
        0.0
    } else {
        x
    }
}

/// Ограничить статический гейн диапазоном 0.25..4.0 (неконечные значения -> 1.0).
#[inline]
pub fn clamp_gain(g: f64) -> f64 {
    if g.is_finite() {
        g.clamp(MIN_GAIN, MAX_GAIN)
    } else {
        DEFAULT_GAIN
    }
}

/// Параметры DSP, разделяемые между UI-потоком и аудио-потоком без блокировок.
#[derive(Debug)]
pub struct DspParams {
    gain_bits: AtomicU64,
    auto_gain: AtomicBool,
    /// Настройки эквалайзера (см. [`crate::eq`]).
    pub eq: crate::eq::EqControl,
}

impl Default for DspParams {
    fn default() -> Self {
        Self::new(DEFAULT_GAIN, false)
    }
}

impl DspParams {
    pub fn new(gain: f64, auto_gain: bool) -> Self {
        Self {
            gain_bits: AtomicU64::new(clamp_gain(gain).to_bits()),
            auto_gain: AtomicBool::new(auto_gain),
            eq: crate::eq::EqControl::default(),
        }
    }

    /// Установить гейн (с клампом), вернуть применённое значение.
    pub fn set_gain(&self, g: f64) -> f64 {
        let g = clamp_gain(g);
        self.gain_bits.store(g.to_bits(), Ordering::Relaxed);
        g
    }

    #[inline]
    pub fn gain(&self) -> f64 {
        f64::from_bits(self.gain_bits.load(Ordering::Relaxed))
    }

    pub fn set_auto_gain(&self, on: bool) {
        self.auto_gain.store(on, Ordering::Relaxed);
    }

    #[inline]
    pub fn auto_gain(&self) -> bool {
        self.auto_gain.load(Ordering::Relaxed)
    }
}

/// Медленный broadcast RMS-автоуровень.
///
/// Уровень (`level`) считается ровно как в Go: раз в 200 мс по реальной RMS-энергии,
/// атака 25%/окно, релиз 8%/окно (~2.5 с), цель RMS 0.22, гейн 1..8.
/// Улучшение против Go: применяемый гейн не прыгает ступенькой на границе окна, а линейно
/// доезжает до нового уровня в течение следующих 200 мс — никакого «zipper noise» и никакой
/// «накачки» на басах (внутри окна гейн не реагирует на отдельные удары).
#[derive(Debug, Clone)]
pub struct RmsLeveler {
    acc: f64,
    count: u32,
    level: f64,
    gain: f64,
    step: f64,
}

impl RmsLeveler {
    pub fn new(initial_gain: f64) -> Self {
        let g = if initial_gain.is_finite() && initial_gain > 0.0 { initial_gain } else { 1.0 };
        Self { acc: 0.0, count: 0, level: g, gain: g, step: 0.0 }
    }

    pub fn reset(&mut self, initial_gain: f64) {
        *self = Self::new(initial_gain);
    }

    /// Текущий применяемый гейн.
    #[inline]
    pub fn gain(&self) -> f64 {
        self.gain
    }

    /// Целевой уровень (аналог `ps.gain` в Go).
    #[inline]
    pub fn level(&self) -> f64 {
        self.level
    }

    /// Обработать фрейм, вернуть гейн для него.
    #[inline]
    pub fn process(&mut self, l: f64, r: f64) -> f64 {
        // плавный доезд к уровню
        if self.step != 0.0 {
            self.gain += self.step;
            if (self.step > 0.0 && self.gain >= self.level) || (self.step < 0.0 && self.gain <= self.level) {
                self.gain = self.level;
                self.step = 0.0;
            }
        }
        self.acc += 0.5 * (l * l + r * r);
        self.count += 1;
        if self.count >= RMS_WINDOW_FRAMES {
            let rms = (self.acc / self.count as f64).sqrt();
            self.acc = 0.0;
            self.count = 0;
            if rms.is_finite() && rms > AUTO_RMS_FLOOR {
                let desired = (AUTO_TARGET_RMS / rms).clamp(AUTO_MIN_GAIN, AUTO_MAX_GAIN);
                if desired < self.level {
                    self.level = self.level * (1.0 - AUTO_ATTACK) + desired * AUTO_ATTACK;
                } else {
                    self.level = self.level * (1.0 - AUTO_RELEASE) + desired * AUTO_RELEASE;
                }
                self.step = (self.level - self.gain) / RMS_WINDOW_FRAMES as f64;
                if self.step.abs() < 1e-12 {
                    self.step = 0.0;
                    self.gain = self.level;
                }
            }
        }
        self.gain
    }
}

/// Чистый линейный ресемплер src -> 48 кГц (алгоритм 1-в-1 с Go-передатчиком).
/// Фаза и предыдущий сэмпл сохраняются между буферами — стыки буферов неслышимы.
#[derive(Debug, Clone)]
pub struct LinearResampler {
    src_rate: u32,
    ratio: f64,
    phase: f64,
    prev_l: f64,
    prev_r: f64,
}

impl LinearResampler {
    pub fn new(src_rate: u32) -> Self {
        let mut s = Self { src_rate: 0, ratio: 1.0, phase: 0.0, prev_l: 0.0, prev_r: 0.0 };
        s.set_rate(src_rate);
        s
    }

    /// Сменить входную частоту (состояние сбрасывается только если частота реально изменилась).
    pub fn set_rate(&mut self, rate: u32) {
        let rate = rate.clamp(MIN_INPUT_RATE, MAX_INPUT_RATE);
        if rate != self.src_rate {
            self.src_rate = rate;
            self.ratio = rate as f64 / OUTPUT_RATE as f64;
            self.reset();
        }
    }

    pub fn reset(&mut self) {
        self.phase = 0.0;
        self.prev_l = 0.0;
        self.prev_r = 0.0;
    }

    #[inline]
    pub fn src_rate(&self) -> u32 {
        self.src_rate
    }

    #[inline]
    pub fn is_passthrough(&self) -> bool {
        self.src_rate == OUTPUT_RATE
    }

    /// Подать один входной фрейм; `emit` вызывается для каждого выходного 48 кГц фрейма.
    #[inline]
    pub fn push<F: FnMut(f64, f64)>(&mut self, l: f64, r: f64, emit: &mut F) {
        if self.is_passthrough() {
            emit(l, r);
            return;
        }
        while self.phase < 1.0 {
            let ol = self.prev_l + (l - self.prev_l) * self.phase;
            let or = self.prev_r + (r - self.prev_r) * self.phase;
            emit(ol, or);
            self.phase += self.ratio;
        }
        self.phase -= 1.0;
        self.prev_l = l;
        self.prev_r = r;
    }
}

/// Решение детектора тишины для очередного пакета.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateDecision {
    /// Отправить как есть.
    Send,
    /// Первый пакет со звуком после паузы: отправить с fade-in.
    SendResume,
    /// Тишина > 1 с: не отправлять.
    Drop,
}

/// Детектор длительной тишины: если пик < 0.0005 длится дольше 1.0 с, отправка
/// приостанавливается, чтобы `pc_audio.go` через 1.5 с чисто закрыл `aplay`.
#[derive(Debug, Clone, Default)]
pub struct SilenceGate {
    silent_frames: u64,
    gated: bool,
}

impl SilenceGate {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn on_packet(&mut self, peak: f64, frames: usize) -> GateDecision {
        if peak.is_nan() || peak < SILENCE_PEAK {
            // peak < порога (NaN тоже считаем тишиной)
            self.silent_frames = self.silent_frames.saturating_add(frames as u64);
            if self.silent_frames > SILENCE_HOLD_FRAMES {
                self.gated = true;
                return GateDecision::Drop;
            }
            GateDecision::Send
        } else {
            self.silent_frames = 0;
            if self.gated {
                self.gated = false;
                return GateDecision::SendResume;
            }
            GateDecision::Send
        }
    }

    #[inline]
    pub fn is_gated(&self) -> bool {
        self.gated
    }

    #[inline]
    pub fn silent_frames(&self) -> u64 {
        self.silent_frames
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    #[test]
    fn limiter_is_bit_exact_linear_below_knee() {
        let n = 200_000;
        for i in 0..=n {
            let x = -0.96 + 1.92 * i as f64 / n as f64;
            assert_eq!(transparent_limit(x).to_bits(), x.to_bits(), "x={x}");
        }
        assert_eq!(transparent_limit(0.96), 0.96);
        assert_eq!(transparent_limit(-0.96), -0.96);
        assert_eq!(transparent_limit(0.0), 0.0);
    }

    #[test]
    fn limiter_never_reaches_full_scale() {
        for x in [0.97, 1.0, 1.5, 5.0, 100.0, 1e9, f64::INFINITY] {
            let y = transparent_limit(x);
            assert!(y < 1.0 && y > 0.96, "x={x} y={y}");
            assert_eq!(transparent_limit(-x), -y);
        }
        assert!(transparent_limit(5.0).abs() < 1.0);
        assert!(transparent_limit(-5.0).abs() < 1.0);
        assert_eq!(transparent_limit(f64::NAN), 0.0);
    }

    #[test]
    fn limiter_is_monotonic_continuous_and_never_clips_int16() {
        let mut prev = transparent_limit(-10.0);
        let mut x = -10.0;
        while x <= 10.0 {
            let y = transparent_limit(x);
            assert!(y >= prev, "not monotonic at {x}");
            assert!(y.abs() < 1.0);
            let s = crate::protocol::sample_to_s16(y);
            assert!((s as i32).abs() <= 32764, "int16 clip at {x}: {s}");
            prev = y;
            x += 0.0007;
        }
        // C1-непрерывность в колене: наклон ≈ 1
        let e = 1e-7;
        let slope = (transparent_limit(0.96 + e) - transparent_limit(0.96)) / e;
        assert!((slope - 1.0).abs() < 1e-3, "slope {slope}");
    }

    #[test]
    fn gain_params_clamp_and_update_atomically() {
        let p = DspParams::new(10.0, false);
        assert_eq!(p.gain(), MAX_GAIN);
        assert_eq!(p.set_gain(0.1), MIN_GAIN);
        assert_eq!(p.set_gain(f64::NAN), DEFAULT_GAIN);
        assert_eq!(p.set_gain(2.5), 2.5);
        assert_eq!(p.gain(), 2.5);
        p.set_auto_gain(true);
        assert!(p.auto_gain());
    }

    fn sine(freq: f64, amp: f64, rate: f64, n: usize, offset: usize) -> Vec<f64> {
        (0..n).map(|i| amp * (2.0 * PI * freq * (i + offset) as f64 / rate).sin()).collect()
    }

    #[test]
    fn resampler_44100_to_48000_count_and_accuracy() {
        let src = sine(1000.0, 0.5, 44_100.0, 44_100, 0);
        let mut rs = LinearResampler::new(44_100);
        let mut out = Vec::new();
        // неравные куски, как отдаёт AudioRecord
        let mut pos = 0;
        let sizes = [441usize, 1000, 7, 4410, 1, 333];
        let mut k = 0;
        while pos < src.len() {
            let n = sizes[k % sizes.len()].min(src.len() - pos);
            for &s in &src[pos..pos + n] {
                rs.push(s, -s, &mut |l, r| out.push((l, r)));
            }
            pos += n;
            k += 1;
        }
        assert!((out.len() as i64 - 48_000).abs() <= 2, "got {}", out.len());
        // Сравнение с идеальным синусом 48 кГц (с учётом задержки в 1 входной сэмпл)
        let delay = 1.0 / 44_100.0;
        let mut max_err = 0.0f64;
        for (i, &(l, r)) in out.iter().enumerate().skip(10) {
            let t = i as f64 / 48_000.0 - delay;
            let ideal = 0.5 * (2.0 * PI * 1000.0 * t).sin();
            max_err = max_err.max((l - ideal).abs());
            assert!((l + r).abs() < 1e-12);
        }
        // линейная интерполяция 1 кГц @ 44.1 кГц: ошибка < 0.5 * (ωΔt)²/8 ≈ 0.0013
        assert!(max_err < 0.003, "max_err {max_err}");
    }

    #[test]
    fn resampler_is_chunk_invariant_and_preserves_phase() {
        let src = sine(440.0, 0.8, 44_100.0, 10_000, 0);
        let mut a = LinearResampler::new(44_100);
        let mut out_a = Vec::new();
        for &s in &src {
            a.push(s, s, &mut |l, _| out_a.push(l));
        }
        let mut b = LinearResampler::new(44_100);
        let mut out_b = Vec::new();
        for chunk in src.chunks(37) {
            for &s in chunk {
                b.push(s, s, &mut |l, _| out_b.push(l));
            }
        }
        assert_eq!(out_a, out_b);
    }

    #[test]
    fn resampler_passthrough_and_other_rates() {
        let mut p = LinearResampler::new(48_000);
        assert!(p.is_passthrough());
        let mut v = Vec::new();
        p.push(0.25, -0.5, &mut |l, r| v.push((l, r)));
        assert_eq!(v, vec![(0.25, -0.5)]);
        for (rate, expect) in [(16_000u32, 48_000usize), (96_000, 48_000), (22_050, 48_000)] {
            let mut r = LinearResampler::new(rate);
            let mut n = 0usize;
            for _ in 0..rate {
                r.push(0.1, 0.1, &mut |_, _| n += 1);
            }
            assert!((n as i64 - expect as i64).abs() <= 2, "rate {rate} -> {n}");
        }
        let mut c = LinearResampler::new(1);
        assert_eq!(c.src_rate(), MIN_INPUT_RATE);
        c.set_rate(10_000_000);
        assert_eq!(c.src_rate(), MAX_INPUT_RATE);
    }

    #[test]
    fn silence_gate_pauses_after_more_than_one_second() {
        let mut g = SilenceGate::new();
        // 200 пакетов по 240 = ровно 1.0 с — ещё отправляем
        for _ in 0..200 {
            assert_eq!(g.on_packet(0.0001, 240), GateDecision::Send);
        }
        assert!(!g.is_gated());
        // дальше > 1.0 с — пауза
        assert_eq!(g.on_packet(0.0, 240), GateDecision::Drop);
        assert!(g.is_gated());
        for _ in 0..1000 {
            assert_eq!(g.on_packet(0.0, 240), GateDecision::Drop);
        }
        // мгновенное возобновление
        assert_eq!(g.on_packet(0.2, 240), GateDecision::SendResume);
        assert_eq!(g.on_packet(0.2, 240), GateDecision::Send);
        assert!(!g.is_gated());
        // короткие паузы (< 1 с) никогда не режутся
        for _ in 0..150 {
            assert_eq!(g.on_packet(0.0, 240), GateDecision::Send);
        }
        assert_eq!(g.on_packet(0.5, 240), GateDecision::Send);
        assert_eq!(g.silent_frames(), 0);
    }

    #[test]
    fn rms_leveler_converges_smoothly_without_pumping() {
        // тихий синус 0.05 (RMS 0.0354) -> желаемый гейн 0.22/0.0354 ≈ 6.22
        let mut lv = RmsLeveler::new(1.0);
        let mut prev = lv.gain();
        let mut max_step = 0.0f64;
        let mut gains = Vec::new();
        for i in 0..48_000 * 30 {
            let x = 0.05 * (2.0 * PI * 220.0 * i as f64 / 48_000.0).sin();
            let g = lv.process(x, x);
            max_step = max_step.max((g - prev).abs());
            prev = g;
            if i % 9600 == 0 {
                gains.push(g);
            }
        }
        let expected = AUTO_TARGET_RMS / (0.05 / 2f64.sqrt());
        assert!((lv.gain() - expected).abs() / expected < 0.01, "gain {} vs {}", lv.gain(), expected);
        // никаких ступенек: за один сэмпл гейн меняется менее чем на 0.0001
        assert!(max_step < 1e-4, "max_step {max_step}");
        // монотонный подъём без колебаний
        for w in gains.windows(2) {
            assert!(w[1] + 1e-9 >= w[0]);
        }
        // громкий сигнал -> гейн уходит к нижней границе 1.0 и держится стабильно
        for i in 0..48_000 * 20 {
            let x = 0.7 * (2.0 * PI * 60.0 * i as f64 / 48_000.0).sin();
            lv.process(x, x);
        }
        assert!((lv.gain() - 1.0).abs() < 0.01, "loud gain {}", lv.gain());
    }

    #[test]
    fn rms_leveler_ignores_individual_bass_hits() {
        // бочка 50 Гц каждые 500 мс: внутри одного 200 мс окна гейн меняется лишь линейно
        let mut lv = RmsLeveler::new(2.0);
        let mut min_g = f64::MAX;
        let mut max_g = 0.0f64;
        for i in 0..48_000 * 20 {
            let t = (i % 24_000) as f64 / 48_000.0;
            let env = (-t * 12.0).exp();
            let x = 0.6 * env * (2.0 * PI * 50.0 * i as f64 / 48_000.0).sin() + 0.02 * (2.0 * PI * 1000.0 * i as f64 / 48_000.0).sin();
            let g = lv.process(x, x);
            if i > 48_000 * 10 {
                min_g = min_g.min(g);
                max_g = max_g.max(g);
            }
        }
        // в установившемся режиме разброс гейна менее ±30% (никакого «качания» на каждом ударе)
        assert!(max_g / min_g < 1.6, "min {min_g} max {max_g}");
    }
}
