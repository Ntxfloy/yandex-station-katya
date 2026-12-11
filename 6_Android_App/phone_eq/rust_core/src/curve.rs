//! Математика АЧХ и план для Android `DynamicsProcessing`.
//!
//! Фильтры описаны аналоговыми RBJ-прототипами (s-плоскость): нет «сжатия» АЧХ у Найквиста
//! и нет зависимости от частоты дискретизации — системный `DynamicsProcessing` (FFT) сам реализует
//! целевую кривую на 44.1/48/96 кГц. Итоговая кривая = AutoEq × сила + 10 полос + бас + верха,
//! она сэмплируется в N логарифмических полос pre-EQ, сверху — входной гейн (предусиление +
//! авто-запас + баланс) и защитный лимитер.

use serde::{Deserialize, Serialize};

pub const BANDS: usize = 10;
pub const BAND_FREQS: [f64; BANDS] = [31.0, 62.0, 125.0, 250.0, 500.0, 1_000.0, 2_000.0, 4_000.0, 8_000.0, 16_000.0];
pub const BAND_Q: f64 = 1.41;
pub const BAND_LIMIT_DB: f64 = 15.0;
pub const PREAMP_MIN_DB: f64 = -15.0;
pub const PREAMP_MAX_DB: f64 = 12.0;
pub const BASS_MAX_DB: f64 = 15.0;
pub const BASS_MIN_HZ: f64 = 30.0;
pub const BASS_MAX_HZ: f64 = 300.0;
pub const BASS_DEFAULT_HZ: f64 = 100.0;
pub const TREBLE_LIMIT_DB: f64 = 12.0;
pub const TREBLE_MIN_HZ: f64 = 2_000.0;
pub const TREBLE_MAX_HZ: f64 = 14_000.0;
pub const TREBLE_DEFAULT_HZ: f64 = 6_000.0;
pub const SHELF_Q: f64 = std::f64::consts::FRAC_1_SQRT_2;
pub const MIN_HZ: f64 = 20.0;
pub const MAX_HZ: f64 = 20_000.0;
pub const DEFAULT_DP_BANDS: usize = 64;
pub const MIN_DP_BANDS: usize = 8;
pub const MAX_DP_BANDS: usize = 128;
pub const DEFAULT_CURVE_POINTS: usize = 128;
/// Верхняя граница последней полосы DP (чтобы покрыть всё до Найквиста при 96 кГц).
pub const DP_LAST_CUTOFF_HZ: f64 = 24_000.0;
/// Баланс ±1 -> полное гашение канала ограничено этим уровнем.
pub const BALANCE_FLOOR_DB: f64 = -60.0;

/// Параметры защитного лимитера (передаются как есть в `DynamicsProcessing.Limiter`).
pub const LIMITER_ATTACK_MS: f64 = 1.0;
pub const LIMITER_RELEASE_MS: f64 = 60.0;
pub const LIMITER_RATIO: f64 = 10.0;
pub const LIMITER_THRESHOLD_DB: f64 = -0.5;

#[inline]
fn fin(v: f64, lo: f64, hi: f64, def: f64) -> f64 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        def
    }
}

fn round2(v: f64) -> f64 {
    let r = (v * 100.0).round() / 100.0;
    if r == 0.0 {
        0.0
    } else {
        r
    }
}

/// Настройки одного профиля (JSON 1-в-1 с Kotlin).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EqSettings {
    pub bands: [f64; BANDS],
    pub preamp_db: f64,
    pub bass_db: f64,
    pub bass_hz: f64,
    pub treble_db: f64,
    pub treble_hz: f64,
    /// Автоматически опускать уровень на пик подъёма АЧХ (ноль клипа).
    pub auto_headroom: bool,
    /// Защитный лимитер на выходе.
    pub limiter: bool,
    /// -1 = только левый канал, +1 = только правый.
    pub balance: f64,
    /// Сила коррекции AutoEq, 0..1.
    pub autoeq_strength: f64,
}

impl Default for EqSettings {
    fn default() -> Self {
        Self {
            bands: [0.0; BANDS],
            preamp_db: 0.0,
            bass_db: 0.0,
            bass_hz: BASS_DEFAULT_HZ,
            treble_db: 0.0,
            treble_hz: TREBLE_DEFAULT_HZ,
            auto_headroom: true,
            limiter: true,
            balance: 0.0,
            autoeq_strength: 1.0,
        }
    }
}

impl EqSettings {
    pub fn sanitized(&self) -> Self {
        let mut s = self.clone();
        for b in s.bands.iter_mut() {
            *b = fin(*b, -BAND_LIMIT_DB, BAND_LIMIT_DB, 0.0);
        }
        s.preamp_db = fin(self.preamp_db, PREAMP_MIN_DB, PREAMP_MAX_DB, 0.0);
        s.bass_db = fin(self.bass_db, 0.0, BASS_MAX_DB, 0.0);
        s.bass_hz = fin(self.bass_hz, BASS_MIN_HZ, BASS_MAX_HZ, BASS_DEFAULT_HZ);
        s.treble_db = fin(self.treble_db, -TREBLE_LIMIT_DB, TREBLE_LIMIT_DB, 0.0);
        s.treble_hz = fin(self.treble_hz, TREBLE_MIN_HZ, TREBLE_MAX_HZ, TREBLE_DEFAULT_HZ);
        s.balance = fin(self.balance, -1.0, 1.0, 0.0);
        s.autoeq_strength = fin(self.autoeq_strength, 0.0, 1.0, 1.0);
        s
    }
}

// ------------------------------------------------------------------------- аналоговые фильтры

/// |a2·(jw)² + a1·(jw) + a0|²
#[inline]
fn quad2(a2: f64, a1: f64, a0: f64, w: f64) -> f64 {
    let re = a0 - a2 * w * w;
    let im = a1 * w;
    re * re + im * im
}

#[inline]
fn ratio_db(num2: f64, den2: f64) -> f64 {
    if num2 <= 0.0 || den2 <= 0.0 || !num2.is_finite() || !den2.is_finite() {
        return 0.0;
    }
    10.0 * (num2 / den2).log10()
}

/// Peaking EQ (RBJ, аналоговый прототип), дБ.
pub fn peaking_db(f: f64, f0: f64, q: f64, gain_db: f64) -> f64 {
    if gain_db == 0.0 || f0 <= 0.0 || q <= 0.0 {
        return 0.0;
    }
    let a = 10f64.powf(gain_db / 40.0);
    let w = f / f0;
    ratio_db(quad2(1.0, a / q, 1.0, w), quad2(1.0, 1.0 / (a * q), 1.0, w))
}

/// Low-shelf (RBJ, аналоговый прототип), дБ: полный `gain_db` ниже f0, 0 дБ выше.
pub fn low_shelf_db(f: f64, f0: f64, q: f64, gain_db: f64) -> f64 {
    if gain_db == 0.0 || f0 <= 0.0 || q <= 0.0 {
        return 0.0;
    }
    let a = 10f64.powf(gain_db / 40.0);
    let k = a.sqrt() / q;
    let w = f / f0;
    20.0 * a.log10() + ratio_db(quad2(1.0, k, a, w), quad2(a, k, 1.0, w))
}

/// High-shelf (RBJ, аналоговый прототип), дБ: 0 дБ ниже f0, полный `gain_db` выше.
pub fn high_shelf_db(f: f64, f0: f64, q: f64, gain_db: f64) -> f64 {
    if gain_db == 0.0 || f0 <= 0.0 || q <= 0.0 {
        return 0.0;
    }
    let a = 10f64.powf(gain_db / 40.0);
    let k = a.sqrt() / q;
    let w = f / f0;
    20.0 * a.log10() + ratio_db(quad2(a, k, 1.0, w), quad2(1.0, k, a, w))
}

// ------------------------------------------------------------------------- точечные кривые

/// Кривая из точек (f, дБ) с линейной интерполяцией по log(f); за пределами — крайние значения.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PointCurve {
    pts: Vec<(f64, f64)>,
}

impl PointCurve {
    /// Отбрасывает мусор, сортирует, удаляет дубли частот, ограничивает усиление ±30 дБ.
    pub fn new(points: &[(f64, f64)]) -> Self {
        let mut pts: Vec<(f64, f64)> = points
            .iter()
            .copied()
            .filter(|(f, g)| f.is_finite() && g.is_finite() && *f > 0.0 && *f <= 100_000.0)
            .map(|(f, g)| (f, g.clamp(-30.0, 30.0)))
            .collect();
        pts.sort_by(|a, b| a.0.total_cmp(&b.0));
        pts.dedup_by(|b, a| (a.0 - b.0).abs() < 1e-9);
        Self { pts }
    }

    pub fn is_empty(&self) -> bool {
        self.pts.is_empty()
    }

    pub fn len(&self) -> usize {
        self.pts.len()
    }

    pub fn points(&self) -> &[(f64, f64)] {
        &self.pts
    }

    pub fn at(&self, f: f64) -> f64 {
        let p = &self.pts;
        match p.len() {
            0 => 0.0,
            1 => p[0].1,
            _ => {
                if f <= p[0].0 {
                    return p[0].1;
                }
                if f >= p[p.len() - 1].0 {
                    return p[p.len() - 1].1;
                }
                let i = p.partition_point(|(x, _)| *x <= f);
                let (f0, g0) = p[i - 1];
                let (f1, g1) = p[i];
                let t = (f.ln() - f0.ln()) / (f1.ln() - f0.ln());
                g0 + (g1 - g0) * t
            }
        }
    }
}

// ------------------------------------------------------------------------- итоговая АЧХ

/// Итоговая активная АЧХ без учёта предусиления, дБ.
pub fn response_db(s: &EqSettings, autoeq: &PointCurve, f: f64) -> f64 {
    let mut db = 0.0;
    for (i, g) in s.bands.iter().enumerate() {
        db += peaking_db(f, BAND_FREQS[i], BAND_Q, *g);
    }
    db += low_shelf_db(f, s.bass_hz, SHELF_Q, s.bass_db);
    db += high_shelf_db(f, s.treble_hz, SHELF_Q, s.treble_db);
    if s.autoeq_strength > 0.0 && !autoeq.is_empty() {
        db += s.autoeq_strength * autoeq.at(f);
    }
    db
}

/// Логарифмическая сетка 20 Гц .. 20 кГц.
pub fn log_grid(n: usize) -> Vec<f64> {
    let n = n.clamp(2, 1024);
    let span = (MAX_HZ / MIN_HZ).ln();
    (0..n).map(|i| MIN_HZ * (span * i as f64 / (n - 1) as f64).exp()).collect()
}

/// Максимальный подъём АЧХ (дБ) на слышимом диапазоне.
pub fn peak_db(s: &EqSettings, autoeq: &PointCurve) -> f64 {
    let mut peak = f64::NEG_INFINITY;
    for f in log_grid(384).into_iter().chain(BAND_FREQS.iter().copied()).chain([s.bass_hz.min(MAX_HZ), s.treble_hz]) {
        peak = peak.max(response_db(s, autoeq, f));
    }
    if peak.is_finite() {
        peak
    } else {
        0.0
    }
}

/// Авто-запас (≤ 0 дБ).
pub fn headroom_db(s: &EqSettings, autoeq: &PointCurve) -> f64 {
    if !s.auto_headroom {
        return 0.0;
    }
    let p = peak_db(s, autoeq);
    if p > 0.0 {
        -p
    } else {
        0.0
    }
}

/// Гейны каналов от баланса: (левый, правый), дБ.
pub fn balance_db(balance: f64) -> (f64, f64) {
    let b = fin(balance, -1.0, 1.0, 0.0);
    let att = |x: f64| if x >= 1.0 { BALANCE_FLOOR_DB } else { (20.0 * (1.0 - x).log10()).max(BALANCE_FLOOR_DB) };
    if b > 0.0 {
        (att(b), 0.0)
    } else if b < 0.0 {
        (0.0, att(-b))
    } else {
        (0.0, 0.0)
    }
}

/// Полоса pre-EQ для `DynamicsProcessing.EqBand(enabled, cutoffFrequency, gain)`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct DpBand {
    /// Верхняя граница полосы, Гц.
    pub cutoff_hz: f64,
    /// Усиление полосы, дБ (АЧХ в геометрическом центре полосы).
    pub gain_db: f64,
    pub center_hz: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct LimiterPlan {
    pub enabled: bool,
    pub attack_ms: f64,
    pub release_ms: f64,
    pub ratio: f64,
    pub threshold_db: f64,
    pub post_gain_db: f64,
}

/// Всё, что Kotlin применяет к `DynamicsProcessing`, плюс кривая для UI.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Plan {
    pub settings: EqSettings,
    pub bands: Vec<DpBand>,
    pub input_gain_l_db: f64,
    pub input_gain_r_db: f64,
    pub limiter: LimiterPlan,
    pub peak_db: f64,
    pub headroom_db: f64,
    pub curve_freqs: Vec<f64>,
    /// Итоговая АЧХ с учётом предусиления и авто-запаса (то, что реально услышит ухо).
    pub curve_db: Vec<f64>,
    /// Только форма ачх без общего уровня (удобнее читать на графике).
    pub shape_db: Vec<f64>,
    /// Отдельно вклад AutoEq (для пунктира на графике), пусто без AutoEq.
    pub autoeq_db: Vec<f64>,
}

/// Посчитать план для `DynamicsProcessing` и кривую для UI.
pub fn plan(settings: &EqSettings, autoeq: &PointCurve, dp_bands: usize, curve_points: usize) -> Plan {
    let s = settings.sanitized();
    let n = dp_bands.clamp(MIN_DP_BANDS, MAX_DP_BANDS);
    let span = (MAX_HZ / MIN_HZ).ln();
    let edge = |k: f64| MIN_HZ * (span * k / n as f64).exp();
    let bands: Vec<DpBand> = (0..n)
        .map(|i| {
            let center = edge(i as f64 + 0.5);
            let cutoff = if i + 1 == n { DP_LAST_CUTOFF_HZ } else { edge(i as f64 + 1.0) };
            DpBand { cutoff_hz: round2(cutoff), gain_db: round2(response_db(&s, autoeq, center)), center_hz: round2(center) }
        })
        .collect();
    let peak = peak_db(&s, autoeq);
    let headroom = headroom_db(&s, autoeq);
    let (bl, br) = balance_db(s.balance);
    let base = s.preamp_db + headroom;
    let curve_freqs = log_grid(curve_points);
    let shape_db: Vec<f64> = curve_freqs.iter().map(|&f| round2(response_db(&s, autoeq, f))).collect();
    let curve_db: Vec<f64> = shape_db.iter().map(|&d| round2(d + base)).collect();
    let autoeq_db: Vec<f64> = if autoeq.is_empty() { Vec::new() } else { curve_freqs.iter().map(|&f| round2(s.autoeq_strength * autoeq.at(f))).collect() };
    Plan {
        limiter: LimiterPlan {
            enabled: s.limiter,
            attack_ms: LIMITER_ATTACK_MS,
            release_ms: LIMITER_RELEASE_MS,
            ratio: LIMITER_RATIO,
            threshold_db: LIMITER_THRESHOLD_DB,
            post_gain_db: 0.0,
        },
        input_gain_l_db: round2(base + bl),
        input_gain_r_db: round2(base + br),
        peak_db: round2(peak),
        headroom_db: round2(headroom),
        settings: s,
        bands,
        curve_freqs: curve_freqs.iter().map(|f| round2(*f)).collect(),
        curve_db,
        shape_db,
        autoeq_db,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn peaking_hits_gain_at_center_and_is_symmetric() {
        for g in [-12.0, -3.0, 6.0, 15.0] {
            assert!(close(peaking_db(1_000.0, 1_000.0, BAND_Q, g), g, 1e-9), "g={g}");
            // симметрия в лог-частоте
            assert!(close(peaking_db(500.0, 1_000.0, BAND_Q, g), peaking_db(2_000.0, 1_000.0, BAND_Q, g), 1e-9));
            // далеко от центра — почти 0
            assert!(peaking_db(20.0, 1_000.0, BAND_Q, g).abs() < 0.1);
        }
        assert_eq!(peaking_db(100.0, 1_000.0, BAND_Q, 0.0), 0.0);
        // срез зеркален подъёму
        assert!(close(peaking_db(700.0, 1_000.0, BAND_Q, 6.0), -peaking_db(700.0, 1_000.0, BAND_Q, -6.0), 1e-9));
    }

    #[test]
    fn shelves_reach_full_gain_on_their_side() {
        assert!(close(low_shelf_db(10.0, 100.0, SHELF_Q, 9.0), 9.0, 0.05));
        assert!(low_shelf_db(5_000.0, 100.0, SHELF_Q, 9.0).abs() < 0.01);
        assert!(close(low_shelf_db(100.0, 100.0, SHELF_Q, 9.0), 4.5, 0.01), "половина усиления на f0");
        assert!(close(high_shelf_db(20_000.0, 6_000.0, SHELF_Q, -6.0), -6.0, 0.2));
        assert!(high_shelf_db(200.0, 6_000.0, SHELF_Q, -6.0).abs() < 0.01);
        assert!(close(high_shelf_db(6_000.0, 6_000.0, SHELF_Q, 8.0), 4.0, 0.01));
    }

    #[test]
    fn point_curve_log_interpolation_and_cleanup() {
        let c = PointCurve::new(&[(1_000.0, 2.0), (100.0, 0.0), (f64::NAN, 5.0), (100.0, 9.0), (10_000.0, -50.0)]);
        assert_eq!(c.len(), 3);
        assert_eq!(c.at(10.0), 0.0);
        assert_eq!(c.at(100.0), 0.0);
        assert!(close(c.at(316.227766), 1.0, 1e-6), "середина декады в log");
        assert_eq!(c.at(1_000.0), 2.0);
        assert_eq!(c.at(50_000.0), -30.0, "кламп ±30 дБ и край");
        assert_eq!(PointCurve::default().at(1_000.0), 0.0);
    }

    #[test]
    fn sanitize_clamps_everything() {
        let mut s = EqSettings { preamp_db: 99.0, bass_db: -4.0, bass_hz: 1.0, treble_hz: f64::NAN, balance: 7.0, autoeq_strength: -1.0, ..Default::default() };
        s.bands[3] = -40.0;
        let c = s.sanitized();
        assert_eq!(c.preamp_db, PREAMP_MAX_DB);
        assert_eq!(c.bass_db, 0.0);
        assert_eq!(c.bass_hz, BASS_MIN_HZ);
        assert_eq!(c.treble_hz, TREBLE_DEFAULT_HZ);
        assert_eq!(c.balance, 1.0);
        assert_eq!(c.autoeq_strength, 0.0);
        assert_eq!(c.bands[3], -BAND_LIMIT_DB);
        let j = serde_json::to_string(&c).expect("ser");
        assert_eq!(serde_json::from_str::<EqSettings>(&j).expect("de"), c);
        let part: EqSettings = serde_json::from_str(r#"{"bass_db":3}"#).expect("partial");
        assert!(part.limiter && part.auto_headroom && part.autoeq_strength == 1.0);
    }

    #[test]
    fn flat_plan_is_neutral() {
        let p = plan(&EqSettings::default(), &PointCurve::default(), 64, 100);
        assert_eq!(p.bands.len(), 64);
        assert!(p.bands.iter().all(|b| b.gain_db == 0.0));
        assert_eq!(p.input_gain_l_db, 0.0);
        assert_eq!(p.input_gain_r_db, 0.0);
        assert_eq!(p.headroom_db, 0.0);
        assert!(p.curve_db.iter().all(|d| *d == 0.0));
        assert!(p.autoeq_db.is_empty());
        assert_eq!(p.curve_freqs.len(), 100);
        // полосы строго возрастают и покрывают весь диапазон
        for w in p.bands.windows(2) {
            assert!(w[1].cutoff_hz > w[0].cutoff_hz);
        }
        assert_eq!(p.bands[63].cutoff_hz, DP_LAST_CUTOFF_HZ);
        assert!(p.bands[0].cutoff_hz > 20.0 && p.bands[0].cutoff_hz < 25.0);
        assert_eq!(plan(&EqSettings::default(), &PointCurve::default(), 1, 2).bands.len(), MIN_DP_BANDS);
    }

    #[test]
    fn bass_boost_plan_has_headroom_and_matching_bands() {
        let mut s = EqSettings { bass_db: 6.0, ..Default::default() };
        s.bands[2] = 4.0;
        let p = plan(&s, &PointCurve::default(), 64, 128);
        assert!(p.peak_db > 6.0 && p.peak_db < 10.5, "peak {}", p.peak_db);
        assert_eq!(p.headroom_db, -p.peak_db);
        assert_eq!(p.input_gain_l_db, p.headroom_db);
        // итоговая кривая нигде не выше 0 дБ -> клипа от EQ нет
        assert!(p.curve_db.iter().all(|d| *d <= 0.011), "{:?}", p.curve_db.iter().cloned().fold(f64::MIN, f64::max));
        // полосы DP совпадают с АЧХ в центрах
        for b in &p.bands {
            assert!(close(b.gain_db, response_db(&s, &PointCurve::default(), b.center_hz), 0.02));
        }
        // без авто-запаса уровень не трогаем, зато лимитер остаётся
        let p2 = plan(&EqSettings { auto_headroom: false, preamp_db: 3.0, ..s.clone() }, &PointCurve::default(), 64, 16);
        assert_eq!(p2.headroom_db, 0.0);
        assert_eq!(p2.input_gain_l_db, 3.0);
        assert!(p2.limiter.enabled);
    }

    #[test]
    fn autoeq_correction_scales_with_strength() {
        let ae = PointCurve::new(&[(20.0, 6.0), (200.0, 6.0), (2_000.0, 0.0), (20_000.0, -4.0)]);
        let s = EqSettings { auto_headroom: false, ..Default::default() };
        let full = plan(&s, &ae, 64, 64);
        let half = plan(&EqSettings { autoeq_strength: 0.5, ..s.clone() }, &ae, 64, 64);
        assert_eq!(full.autoeq_db.len(), 64);
        assert!(close(full.curve_db[0], 6.0, 0.01));
        assert!(close(half.curve_db[0], 3.0, 0.01));
        assert!(close(full.curve_db[63], -4.0, 0.01));
        let off = plan(&EqSettings { autoeq_strength: 0.0, ..s }, &ae, 64, 64);
        assert!(off.curve_db.iter().all(|d| *d == 0.0));
        // с авто-запасом подъём AutoEq компенсируется
        let safe = plan(&EqSettings::default(), &ae, 64, 64);
        assert!(close(safe.headroom_db, -6.0, 0.01));
    }

    #[test]
    fn balance_attenuates_one_side() {
        assert_eq!(balance_db(0.0), (0.0, 0.0));
        let (l, r) = balance_db(0.5);
        assert!(close(l, -6.02, 0.01) && r == 0.0);
        let (l, r) = balance_db(-1.0);
        assert!(l == 0.0 && r == BALANCE_FLOOR_DB);
        let p = plan(&EqSettings { balance: -0.5, ..Default::default() }, &PointCurve::default(), 16, 8);
        assert!(p.input_gain_l_db == 0.0 && close(p.input_gain_r_db, -6.02, 0.01));
    }
}
