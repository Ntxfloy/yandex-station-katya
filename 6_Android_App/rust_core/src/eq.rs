//! Эквалайзер (100% Rust, 48 кГц, f64). Стоит в конвейере сразу после ресемплера — до гейна,
//! RMS-автоуровня и прозрачного лимитера.
//!
//! * 10 полос графического EQ: 31 Гц … 16 кГц, peaking RBJ, Q 1.41 (= 1 октава), ±12 дБ.
//! * «Бас-буст» — low-shelf 40..250 Гц, 0..+12 дБ.
//! * «Верха» — high-shelf 7.5 кГц, ±12 дБ.
//! * «Защита динамика» — ФВЧ Баттерворта 2-го порядка 20..200 Гц: срезает инфрабас, который
//!   маленький динамик Станции всё равно не играет, но который съедает запас и даёт хрип.
//! * «Виртуальный бас» — психоакустика в духе MaxxBass: из баса < 120 Гц двухполупериодным
//!   выпрямлением рождаются гармоники 2f/4f (уровне-независимо), мозг «достраивает» фундаментал.
//! * «Авто-запас» — предусилитель автоматически опускается на максимум подъёма АЧХ, поэтому
//!   буст баса не уводит сигнал в лимитер (никакого клипа и «хрипа»).
//! * Любое изменение применяется на лету без щелчков: параметры доезжают до цели блоками по
//!   32 сэмпла (≤0.2 дБ и ≤1/20 октавы за блок), предусилитель — гладко посэмплово.
//! * Плоский/выключенный EQ = бит-в-бит обход (никакой лишней математики в тракте).
//! * Аудио-поток не блокируется: UI пишет под `Mutex` + счётчик поколений, аудио-поток делает
//!   только `try_lock` и только когда поколение сменилось. Ни одной аллокации в горячем пути.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::f64::consts::PI;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, TryLockError};

pub const EQ_RATE: f64 = 48_000.0;
pub const BANDS: usize = 10;
pub const BAND_FREQS: [f64; BANDS] = [31.0, 62.0, 125.0, 250.0, 500.0, 1_000.0, 2_000.0, 4_000.0, 8_000.0, 16_000.0];
pub const BAND_Q: f64 = 1.41;
pub const BAND_LIMIT_DB: f64 = 12.0;
pub const PREAMP_MIN_DB: f64 = -12.0;
pub const PREAMP_MAX_DB: f64 = 6.0;
pub const BASS_MAX_DB: f64 = 12.0;
pub const BASS_MIN_HZ: f64 = 40.0;
pub const BASS_MAX_HZ: f64 = 250.0;
pub const BASS_DEFAULT_HZ: f64 = 100.0;
pub const TREBLE_LIMIT_DB: f64 = 12.0;
pub const TREBLE_HZ: f64 = 7_500.0;
pub const HPF_MIN_HZ: f64 = 20.0;
pub const HPF_MAX_HZ: f64 = 200.0;
pub const VB_CUTOFF_HZ: f64 = 120.0;
pub const CURVE_MIN_HZ: f64 = 20.0;
pub const CURVE_MAX_HZ: f64 = 20_000.0;
pub const DEFAULT_CURVE_POINTS: usize = 96;

/// «Выключенный» ФВЧ: на этой частоте слот считается тождественным и не обрабатывается.
const HPF_OFF_HZ: f64 = 5.0;
const SHELF_Q: f64 = std::f64::consts::FRAC_1_SQRT_2;
const BUTTER_Q: f64 = std::f64::consts::FRAC_1_SQRT_2;
/// Убирает DC после выпрямителя и остатки фундаментала.
const VB_HP_HZ: f64 = 80.0;
/// Верхняя граница генерируемых гармоник.
const VB_LP_HZ: f64 = 500.0;
const VB_MIX: f64 = 1.5;
/// Доп. запас на энергию виртуального баса (нелинейность не видна в АЧХ).
const VB_HEADROOM_DB: f64 = 2.0;
const BLOCK: u32 = 32;
const MAX_DB_STEP: f64 = 0.2;
const MAX_OCT_STEP: f64 = 0.05;
const VB_STEP: f64 = 0.02;
/// Посэмпловое сглаживание предусилителя (~5 мс).
const PRE_SMOOTH: f64 = 0.004;

const SLOTS: usize = BANDS + 3;
const SLOT_HPF: usize = 0;
const SLOT_BASS: usize = 1;
const SLOT_BAND0: usize = 2;
const SLOT_TREBLE: usize = SLOT_BAND0 + BANDS;

#[inline]
fn fin(v: f64, lo: f64, hi: f64, def: f64) -> f64 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        def
    }
}

#[inline]
pub fn db_to_lin(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

#[inline]
fn approach(cur: f64, tgt: f64, max: f64) -> f64 {
    let d = tgt - cur;
    if d.abs() <= max {
        tgt
    } else {
        cur + max.copysign(d)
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

// ---------------------------------------------------------------------------------- настройки

/// Настройки эквалайзера (JSON-формат для Kotlin и SharedPreferences).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EqSettings {
    pub enabled: bool,
    /// Полосы 31..16k, дБ (±12).
    pub bands: [f64; BANDS],
    /// Ручное предусиление, дБ (-12..+6).
    pub preamp_db: f64,
    /// Бас-буст (low-shelf), дБ (0..+12).
    pub bass_db: f64,
    /// Частота бас-шельфа, Гц (40..250).
    pub bass_hz: f64,
    /// Верха (high-shelf 7.5 кГц), дБ (±12).
    pub treble_db: f64,
    /// ФВЧ «защита динамика», Гц: 0 = выкл, иначе 20..200.
    pub hpf_hz: f64,
    /// Виртуальный бас, 0..1.
    pub virtual_bass: f64,
    /// Авто-запас: предусилитель опускается на пик подъёма АЧХ.
    pub auto_headroom: bool,
}

impl Default for EqSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            bands: [0.0; BANDS],
            preamp_db: 0.0,
            bass_db: 0.0,
            bass_hz: BASS_DEFAULT_HZ,
            treble_db: 0.0,
            hpf_hz: 0.0,
            virtual_bass: 0.0,
            auto_headroom: true,
        }
    }
}

impl EqSettings {
    /// Привести в допустимые диапазоны (NaN/inf -> значения по умолчанию).
    pub fn sanitized(&self) -> Self {
        let mut s = *self;
        for b in s.bands.iter_mut() {
            *b = fin(*b, -BAND_LIMIT_DB, BAND_LIMIT_DB, 0.0);
        }
        s.preamp_db = fin(self.preamp_db, PREAMP_MIN_DB, PREAMP_MAX_DB, 0.0);
        s.bass_db = fin(self.bass_db, 0.0, BASS_MAX_DB, 0.0);
        s.bass_hz = fin(self.bass_hz, BASS_MIN_HZ, BASS_MAX_HZ, BASS_DEFAULT_HZ);
        s.treble_db = fin(self.treble_db, -TREBLE_LIMIT_DB, TREBLE_LIMIT_DB, 0.0);
        s.hpf_hz = if self.hpf_hz.is_finite() && self.hpf_hz >= HPF_MIN_HZ * 0.5 { self.hpf_hz.clamp(HPF_MIN_HZ, HPF_MAX_HZ) } else { 0.0 };
        s.virtual_bass = fin(self.virtual_bass, 0.0, 1.0, 0.0);
        s
    }

    /// Звук не меняется (независимо от `enabled`).
    pub fn is_flat(&self) -> bool {
        self.bands.iter().all(|b| *b == 0.0)
            && self.preamp_db == 0.0
            && self.bass_db == 0.0
            && self.treble_db == 0.0
            && self.hpf_hz == 0.0
            && self.virtual_bass == 0.0
    }
}

// ---------------------------------------------------------------------------------- биквады

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Peak,
    LowShelf,
    HighShelf,
    HighPass,
}

fn slot_kind(i: usize) -> Kind {
    match i {
        SLOT_HPF => Kind::HighPass,
        SLOT_BASS => Kind::LowShelf,
        SLOT_TREBLE => Kind::HighShelf,
        _ => Kind::Peak,
    }
}

/// Нормированные коэффициенты биквада (a0 = 1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Coefs {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a1: f64,
    pub a2: f64,
}

impl Coefs {
    pub const IDENTITY: Self = Self { b0: 1.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0 };

    fn norm(b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64) -> Self {
        let inv = 1.0 / a0;
        Self { b0: b0 * inv, b1: b1 * inv, b2: b2 * inv, a1: a1 * inv, a2: a2 * inv }
    }

    #[inline]
    fn w0(hz: f64) -> f64 {
        2.0 * PI * hz.clamp(1.0, EQ_RATE * 0.49) / EQ_RATE
    }

    /// RBJ peaking EQ.
    pub fn peaking(hz: f64, q: f64, db: f64) -> Self {
        if db == 0.0 {
            return Self::IDENTITY;
        }
        let a = 10f64.powf(db / 40.0);
        let (sn, cs) = Self::w0(hz).sin_cos();
        let al = sn / (2.0 * q);
        Self::norm(1.0 + al * a, -2.0 * cs, 1.0 - al * a, 1.0 + al / a, -2.0 * cs, 1.0 - al / a)
    }

    /// RBJ low-shelf (S = 1).
    pub fn low_shelf(hz: f64, db: f64) -> Self {
        if db == 0.0 {
            return Self::IDENTITY;
        }
        let a = 10f64.powf(db / 40.0);
        let (sn, cs) = Self::w0(hz).sin_cos();
        let al = sn / (2.0 * SHELF_Q);
        let k = 2.0 * a.sqrt() * al;
        Self::norm(
            a * ((a + 1.0) - (a - 1.0) * cs + k),
            2.0 * a * ((a - 1.0) - (a + 1.0) * cs),
            a * ((a + 1.0) - (a - 1.0) * cs - k),
            (a + 1.0) + (a - 1.0) * cs + k,
            -2.0 * ((a - 1.0) + (a + 1.0) * cs),
            (a + 1.0) + (a - 1.0) * cs - k,
        )
    }

    /// RBJ high-shelf (S = 1).
    pub fn high_shelf(hz: f64, db: f64) -> Self {
        if db == 0.0 {
            return Self::IDENTITY;
        }
        let a = 10f64.powf(db / 40.0);
        let (sn, cs) = Self::w0(hz).sin_cos();
        let al = sn / (2.0 * SHELF_Q);
        let k = 2.0 * a.sqrt() * al;
        Self::norm(
            a * ((a + 1.0) + (a - 1.0) * cs + k),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * cs),
            a * ((a + 1.0) + (a - 1.0) * cs - k),
            (a + 1.0) - (a - 1.0) * cs + k,
            2.0 * ((a - 1.0) - (a + 1.0) * cs),
            (a + 1.0) - (a - 1.0) * cs - k,
        )
    }

    /// Баттерворт ФВЧ 2-го порядка (Q = 0.707).
    pub fn highpass(hz: f64, q: f64) -> Self {
        let (sn, cs) = Self::w0(hz).sin_cos();
        let al = sn / (2.0 * q);
        Self::norm((1.0 + cs) / 2.0, -(1.0 + cs), (1.0 + cs) / 2.0, 1.0 + al, -2.0 * cs, 1.0 - al)
    }

    /// Баттерворт ФНЧ 2-го порядка.
    pub fn lowpass(hz: f64, q: f64) -> Self {
        let (sn, cs) = Self::w0(hz).sin_cos();
        let al = sn / (2.0 * q);
        Self::norm((1.0 - cs) / 2.0, 1.0 - cs, (1.0 - cs) / 2.0, 1.0 + al, -2.0 * cs, 1.0 - al)
    }

    /// |H(f)| в дБ.
    pub fn magnitude_db(&self, hz: f64) -> f64 {
        let w = 2.0 * PI * hz / EQ_RATE;
        let (s1, c1) = w.sin_cos();
        let (s2, c2) = (2.0 * w).sin_cos();
        let nr = self.b0 + self.b1 * c1 + self.b2 * c2;
        let ni = -(self.b1 * s1 + self.b2 * s2);
        let dr = 1.0 + self.a1 * c1 + self.a2 * c2;
        let di = -(self.a1 * s1 + self.a2 * s2);
        let num = nr * nr + ni * ni;
        let den = dr * dr + di * di;
        if num <= 0.0 || den <= 0.0 || !num.is_finite() || !den.is_finite() {
            return -200.0;
        }
        10.0 * (num / den).log10()
    }
}

fn is_identity(kind: Kind, hz: f64, db: f64) -> bool {
    match kind {
        Kind::HighPass => hz <= HPF_OFF_HZ + 1e-9,
        _ => db == 0.0,
    }
}

fn design(kind: Kind, hz: f64, db: f64) -> Coefs {
    if is_identity(kind, hz, db) {
        return Coefs::IDENTITY;
    }
    match kind {
        Kind::Peak => Coefs::peaking(hz, BAND_Q, db),
        Kind::LowShelf => Coefs::low_shelf(hz, db),
        Kind::HighShelf => Coefs::high_shelf(hz, db),
        Kind::HighPass => Coefs::highpass(hz, BUTTER_Q),
    }
}

/// Целевые (частота, усиление) каждого слота. Выключенный EQ -> всё нейтрально.
fn slot_targets(s: &EqSettings) -> [(f64, f64); SLOTS] {
    let mut t = [(1_000.0, 0.0); SLOTS];
    t[SLOT_HPF] = (HPF_OFF_HZ, 0.0);
    t[SLOT_BASS] = (s.bass_hz, 0.0);
    for (i, f) in BAND_FREQS.iter().enumerate() {
        t[SLOT_BAND0 + i] = (*f, 0.0);
    }
    t[SLOT_TREBLE] = (TREBLE_HZ, 0.0);
    if s.enabled {
        if s.hpf_hz > 0.0 {
            t[SLOT_HPF].0 = s.hpf_hz;
        }
        t[SLOT_BASS].1 = s.bass_db;
        for (i, b) in s.bands.iter().enumerate() {
            t[SLOT_BAND0 + i].1 = *b;
        }
        t[SLOT_TREBLE].1 = s.treble_db;
    }
    t
}

fn designed(s: &EqSettings) -> [Coefs; SLOTS] {
    let t = slot_targets(s);
    std::array::from_fn(|i| design(slot_kind(i), t[i].0, t[i].1))
}

fn response_with(c: &[Coefs; SLOTS], hz: f64) -> f64 {
    c.iter().filter(|c| **c != Coefs::IDENTITY).map(|c| c.magnitude_db(hz)).sum()
}

/// Логарифмическая сетка частот 20 Гц..20 кГц.
pub fn curve_freqs(n: usize) -> Vec<f64> {
    let n = n.clamp(2, 512);
    let span = (CURVE_MAX_HZ / CURVE_MIN_HZ).ln();
    (0..n).map(|i| CURVE_MIN_HZ * (span * i as f64 / (n - 1) as f64).exp()).collect()
}

/// АЧХ фильтров (без предусиления) на частоте `hz`, дБ.
pub fn filters_response_db(s: &EqSettings, hz: f64) -> f64 {
    response_with(&designed(s), hz)
}

/// Максимальный подъём АЧХ фильтров по слышимому диапазону, дБ.
pub fn peak_boost_db(s: &EqSettings) -> f64 {
    let c = designed(s);
    let mut peak = f64::NEG_INFINITY;
    for f in curve_freqs(256).into_iter().chain(BAND_FREQS.iter().copied()).chain([s.bass_hz, TREBLE_HZ]) {
        peak = peak.max(response_with(&c, f));
    }
    if peak.is_finite() {
        peak
    } else {
        0.0
    }
}

/// Автоматический запас (≤ 0 дБ), который реально применяется к сигналу.
pub fn auto_headroom_db(s: &EqSettings) -> f64 {
    if !(s.enabled && s.auto_headroom) {
        return 0.0;
    }
    let h = -(peak_boost_db(s).max(0.0) + s.virtual_bass * VB_HEADROOM_DB);
    if h > -1e-9 {
        0.0
    } else {
        h
    }
}

/// Снимок для UI: настройки, запас, пик и кривая АЧХ (кривая показывается всегда «как если бы
/// EQ был включён» — UI сам приглушает её при `enabled=false`).
pub fn snapshot_json(s: &EqSettings, points: usize) -> Value {
    let on = EqSettings { enabled: true, ..*s };
    let c = designed(&on);
    let freqs = curve_freqs(points);
    let curve: Vec<f64> = freqs.iter().map(|&f| round2(response_with(&c, f) + on.preamp_db)).collect();
    let headroom = auto_headroom_db(s);
    json!({
        "settings": s,
        "headroom_db": round2(headroom),
        "peak_db": round2(peak_boost_db(&on)),
        "effective_preamp_db": round2(if s.enabled { s.preamp_db + headroom } else { 0.0 }),
        "freqs": freqs.iter().map(|f| f.round()).collect::<Vec<f64>>(),
        "curve": curve,
        "band_freqs": BAND_FREQS,
    })
}

// ---------------------------------------------------------------------------------- состояние

#[derive(Debug, Clone, Copy, Default)]
struct Bq {
    z1: f64,
    z2: f64,
}

impl Bq {
    /// Transposed Direct Form II — устойчива к смене коэффициентов на лету.
    #[inline]
    fn tick(&mut self, c: &Coefs, x: f64) -> f64 {
        let y = c.b0 * x + self.z1;
        self.z1 = c.b1 * x - c.a1 * y + self.z2;
        self.z2 = c.b2 * x - c.a2 * y;
        y
    }
}

#[derive(Debug, Clone, Copy)]
struct Slot {
    kind: Kind,
    hz: f64,
    db: f64,
    tgt_hz: f64,
    tgt_db: f64,
    c: Coefs,
    st: [Bq; 2],
    active: bool,
}

impl Slot {
    fn new(kind: Kind, hz: f64, db: f64) -> Self {
        let mut s = Self { kind, hz, db, tgt_hz: hz, tgt_db: db, c: Coefs::IDENTITY, st: [Bq::default(); 2], active: false };
        s.redesign();
        s
    }

    fn redesign(&mut self) {
        self.active = !is_identity(self.kind, self.hz, self.db);
        if self.active {
            self.c = design(self.kind, self.hz, self.db);
        } else {
            self.c = Coefs::IDENTITY;
            self.st = [Bq::default(); 2];
        }
    }

    fn snap(&mut self) {
        self.hz = self.tgt_hz;
        self.db = self.tgt_db;
        self.st = [Bq::default(); 2];
        self.redesign();
    }

    /// Сдвинуть параметры на один шаг к цели. `true` — что-то изменилось.
    fn step(&mut self) -> bool {
        if self.hz == self.tgt_hz && self.db == self.tgt_db {
            return false;
        }
        self.db = approach(self.db, self.tgt_db, MAX_DB_STEP);
        if self.hz != self.tgt_hz {
            let lt = self.tgt_hz.log2();
            let n = approach(self.hz.log2(), lt, MAX_OCT_STEP);
            self.hz = if n == lt { self.tgt_hz } else { n.exp2() };
        }
        self.redesign();
        true
    }
}

/// Психоакустический «виртуальный бас»: LPF 120 Гц -> |x| -> HPF 80 Гц -> LPF 500 Гц.
#[derive(Debug, Clone, Copy)]
struct VirtualBass {
    lp_in: Coefs,
    hp: Coefs,
    lp_out: Coefs,
    st: [[Bq; 3]; 2],
}

impl VirtualBass {
    fn new() -> Self {
        Self {
            lp_in: Coefs::lowpass(VB_CUTOFF_HZ, BUTTER_Q),
            hp: Coefs::highpass(VB_HP_HZ, BUTTER_Q),
            lp_out: Coefs::lowpass(VB_LP_HZ, BUTTER_Q),
            st: [[Bq::default(); 3]; 2],
        }
    }

    #[inline]
    fn harmonics(&mut self, ch: usize, x: f64) -> f64 {
        let s = &mut self.st[ch];
        let low = s[0].tick(&self.lp_in, x);
        let h = s[1].tick(&self.hp, low.abs());
        s[2].tick(&self.lp_out, h)
    }

    fn reset(&mut self) {
        self.st = [[Bq::default(); 3]; 2];
    }
}

/// Эквалайзер одного стрима (живёт внутри `AudioPipeline`, только аудио-поток).
#[derive(Debug, Clone)]
pub struct Equalizer {
    slots: [Slot; SLOTS],
    vb: VirtualBass,
    vb_amt: f64,
    vb_tgt: f64,
    pre: f64,
    pre_tgt: f64,
    seen_gen: u64,
    loaded: bool,
    converged: bool,
    bypass: bool,
    block_pos: u32,
}

impl Default for Equalizer {
    fn default() -> Self {
        Self::new()
    }
}

impl Equalizer {
    /// Нейтральный (обход) до первой синхронизации с [`EqControl`].
    pub fn new() -> Self {
        let t = slot_targets(&EqSettings { enabled: false, ..EqSettings::default() });
        Self {
            slots: std::array::from_fn(|i| Slot::new(slot_kind(i), t[i].0, t[i].1)),
            vb: VirtualBass::new(),
            vb_amt: 0.0,
            vb_tgt: 0.0,
            pre: 1.0,
            pre_tgt: 1.0,
            seen_gen: 0,
            loaded: false,
            converged: true,
            bypass: true,
            block_pos: 0,
        }
    }

    /// Подхватить новые настройки, если они менялись. Первая загрузка применяется мгновенно
    /// (старт стрима), последующие — плавно. Без блокировок: `try_lock`.
    pub fn sync(&mut self, ctl: &EqControl) -> bool {
        match ctl.try_load(&mut self.seen_gen) {
            Some((s, headroom)) => {
                let snap = !self.loaded;
                self.loaded = true;
                self.set_targets(&s, headroom, snap);
                true
            }
            None => false,
        }
    }

    pub fn set_targets(&mut self, s: &EqSettings, headroom_db: f64, snap: bool) {
        let t = slot_targets(s);
        for (slot, &(hz, db)) in self.slots.iter_mut().zip(t.iter()) {
            slot.tgt_hz = hz;
            slot.tgt_db = db;
            if snap {
                slot.snap();
            }
        }
        self.vb_tgt = if s.enabled { s.virtual_bass } else { 0.0 };
        self.pre_tgt = if s.enabled { db_to_lin(s.preamp_db + headroom_db) } else { 1.0 };
        if snap {
            self.vb_amt = self.vb_tgt;
            self.pre = self.pre_tgt;
            self.vb.reset();
        }
        self.converged = false;
        self.block_pos = 0;
        self.update_bypass();
    }

    /// Сейчас EQ ничего не делает (бит-в-бит обход)?
    pub fn is_bypassed(&self) -> bool {
        self.bypass
    }

    /// Текущий линейный предусилитель (для тестов/метрик).
    pub fn preamp(&self) -> f64 {
        self.pre
    }

    fn update_bypass(&mut self) {
        self.bypass = self.converged && self.vb_amt == 0.0 && self.pre == 1.0 && self.slots.iter().all(|s| !s.active);
    }

    fn step_block(&mut self) {
        let mut changed = false;
        for s in self.slots.iter_mut() {
            changed |= s.step();
        }
        if self.vb_amt != self.vb_tgt {
            self.vb_amt = approach(self.vb_amt, self.vb_tgt, VB_STEP);
            if self.vb_amt == 0.0 {
                self.vb.reset();
            }
            changed = true;
        }
        if self.pre != self.pre_tgt {
            changed = true;
        }
        if !changed {
            self.converged = true;
        }
        self.update_bypass();
    }

    fn reset_states(&mut self) {
        for s in self.slots.iter_mut() {
            s.st = [Bq::default(); 2];
        }
        self.vb.reset();
    }

    /// Обработать один стерео-фрейм 48 кГц.
    #[inline]
    pub fn process(&mut self, l: f64, r: f64) -> (f64, f64) {
        if !self.converged {
            if self.block_pos == 0 {
                self.step_block();
            }
            self.block_pos += 1;
            if self.block_pos >= BLOCK {
                self.block_pos = 0;
            }
            let d = self.pre_tgt - self.pre;
            if d != 0.0 {
                if d.abs() < 1e-7 {
                    self.pre = self.pre_tgt;
                } else {
                    self.pre += d * PRE_SMOOTH;
                }
            }
        }
        if self.bypass {
            return (l, r);
        }
        let (mut yl, mut yr) = (l, r);
        for s in self.slots.iter_mut() {
            if s.active {
                yl = s.st[0].tick(&s.c, yl);
                yr = s.st[1].tick(&s.c, yr);
            }
        }
        if self.vb_amt > 0.0 {
            let k = self.vb_amt * VB_MIX;
            yl += k * self.vb.harmonics(0, l);
            yr += k * self.vb.harmonics(1, r);
        }
        yl *= self.pre;
        yr *= self.pre;
        if yl.is_finite() && yr.is_finite() {
            (yl, yr)
        } else {
            self.reset_states();
            (0.0, 0.0)
        }
    }
}

// ---------------------------------------------------------------------------------- контроль

/// Разделяемые настройки EQ: UI-поток пишет, аудио-поток читает без ожидания.
#[derive(Debug)]
pub struct EqControl {
    gen: AtomicU64,
    shared: Mutex<(EqSettings, f64)>,
}

impl Default for EqControl {
    fn default() -> Self {
        Self::new(EqSettings::default())
    }
}

impl EqControl {
    pub fn new(s: EqSettings) -> Self {
        let s = s.sanitized();
        Self { gen: AtomicU64::new(1), shared: Mutex::new((s, auto_headroom_db(&s))) }
    }

    /// Применить (с санацией), вернуть применённые настройки.
    pub fn set(&self, s: EqSettings) -> EqSettings {
        let s = s.sanitized();
        let h = auto_headroom_db(&s);
        {
            let mut g = self.shared.lock().unwrap_or_else(|p| p.into_inner());
            *g = (s, h);
        }
        self.gen.fetch_add(1, Ordering::AcqRel);
        s
    }

    pub fn settings(&self) -> EqSettings {
        self.shared.lock().unwrap_or_else(|p| p.into_inner()).0
    }

    pub fn generation(&self) -> u64 {
        self.gen.load(Ordering::Acquire)
    }

    /// Для аудио-потока: `Some` только если поколение сменилось и замок свободен прямо сейчас.
    pub fn try_load(&self, seen: &mut u64) -> Option<(EqSettings, f64)> {
        let g = self.gen.load(Ordering::Acquire);
        if g == *seen {
            return None;
        }
        match self.shared.try_lock() {
            Ok(v) => {
                *seen = g;
                Some(*v)
            }
            Err(TryLockError::Poisoned(p)) => {
                *seen = g;
                Some(*p.into_inner())
            }
            Err(TryLockError::WouldBlock) => None,
        }
    }
}

// ---------------------------------------------------------------------------------- пресеты

#[derive(Debug, Clone, Serialize)]
pub struct EqPreset {
    pub id: &'static str,
    pub name: &'static str,
    pub hint: &'static str,
    pub settings: EqSettings,
}

#[allow(clippy::too_many_arguments)]
fn preset(id: &'static str, name: &'static str, hint: &'static str, bands: [f64; BANDS], bass: (f64, f64), treble_db: f64, hpf_hz: f64, virtual_bass: f64) -> EqPreset {
    EqPreset {
        id,
        name,
        hint,
        settings: EqSettings { enabled: true, bands, preamp_db: 0.0, bass_db: bass.0, bass_hz: bass.1, treble_db, hpf_hz, virtual_bass, auto_headroom: true },
    }
}

/// Встроенные пресеты (рассчитаны на маленький динамик Станции Лайт).
pub fn builtin_presets() -> Vec<EqPreset> {
    vec![
        preset("flat", "Ровно", "Без обработки: звук бит-в-бит как в источнике", [0.0; BANDS], (0.0, 100.0), 0.0, 0.0, 0.0),
        preset(
            "station_lite",
            "Станция Лайт+",
            "Компенсация маленького динамика: плотный низ без хрипа и чуть больше воздуха",
            [0.0, 0.0, 2.0, 2.0, 0.0, -1.0, 0.0, 1.0, 2.0, 1.0],
            (4.0, 120.0),
            1.0,
            55.0,
            0.45,
        ),
        preset("bass_boost", "Бас-буст", "Больше низа там, где динамик реально играет (100–250 Гц)", [0.0, 1.0, 4.0, 3.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0], (6.0, 100.0), 0.0, 40.0, 0.3),
        preset("mega_bass", "Мега-бас", "Максимум баса + виртуальный бас. Авто-запас держит без клипа", [0.0, 1.0, 4.0, 3.0, 1.0, 0.0, -1.0, 0.0, 0.0, 0.0], (8.0, 110.0), 0.0, 45.0, 0.6),
        preset("hiphop", "Хип-хоп", "Жирная бочка и 808, читаемый вокал", [0.0, 3.0, 5.0, 3.0, 0.0, -1.0, 1.0, 0.0, 1.0, 2.0], (5.0, 80.0), 0.0, 35.0, 0.4),
        preset("edm", "Электро", "Плотный низ и яркие верха для EDM", [0.0, 3.0, 5.0, 2.0, 0.0, -1.0, 0.0, 2.0, 3.0, 3.0], (4.0, 90.0), 1.0, 35.0, 0.35),
        preset("rock", "Рок", "Гитары вперёд, панч в низе, «V»-образная кривая", [0.0, 2.0, 4.0, 2.0, -1.0, -1.0, 1.0, 3.0, 4.0, 3.0], (2.0, 100.0), 0.0, 30.0, 0.15),
        preset("pop", "Поп", "Тёплый низ-середина и вокал на переднем плане", [-1.0, 1.0, 3.0, 4.0, 2.0, -1.0, -1.0, 0.0, 1.0, 2.0], (1.0, 100.0), 1.0, 30.0, 0.1),
        preset("jazz", "Джаз", "Мягко и естественно, чуть больше воздуха", [0.0, 1.0, 2.0, 1.0, 0.0, -1.0, 0.0, 1.0, 2.0, 2.0], (1.0, 100.0), 1.0, 0.0, 0.0),
        preset("classic", "Классика", "Почти ровно: только детальность и пространство", [0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 2.0, 3.0], (0.0, 100.0), 1.0, 0.0, 0.0),
        preset("vocal", "Голос", "Подкасты и речь: разборчиво, без гула", [0.0, 0.0, -2.0, -1.0, 1.0, 3.0, 4.0, 3.0, 1.0, 0.0], (0.0, 100.0), 0.0, 90.0, 0.0),
        preset("night", "Ночной", "Тихо и разборчиво: бас не «бубнит» за стеной, вместо него виртуальный", [0.0, -2.0, -3.0, -2.0, 0.0, 1.0, 2.0, 2.0, 1.0, 0.0], (0.0, 100.0), 0.0, 80.0, 0.35),
    ]
}

pub fn presets_json() -> Value {
    serde_json::to_value(builtin_presets()).unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: usize = 48_000;

    fn sine(f: f64, amp: f64, n: usize) -> f64 {
        amp * (2.0 * PI * f * n as f64 / EQ_RATE).sin()
    }

    /// Амплитуда компоненты `f` (окно — целое число секунд, частоты целые -> точный DFT-бин).
    fn amp_at(y: &[f64], f: f64) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for (n, &v) in y.iter().enumerate() {
            let ph = 2.0 * PI * f * n as f64 / EQ_RATE;
            re += v * ph.cos();
            im += v * ph.sin();
        }
        2.0 * (re * re + im * im).sqrt() / y.len() as f64
    }

    fn db(x: f64) -> f64 {
        20.0 * x.log10()
    }

    fn eq_with(s: EqSettings) -> Equalizer {
        let ctl = EqControl::new(s);
        let mut eq = Equalizer::new();
        assert!(eq.sync(&ctl));
        eq
    }

    /// Прогнать синус: 0.5 с на установление, вернуть следующую 1 с (левый канал).
    fn run(eq: &mut Equalizer, f: f64, amp: f64) -> Vec<f64> {
        let mut out = Vec::with_capacity(SR);
        for n in 0..SR + SR / 2 {
            let x = sine(f, amp, n);
            let (l, r) = eq.process(x, x);
            assert_eq!(l.to_bits(), r.to_bits());
            if n >= SR / 2 {
                out.push(l);
            }
        }
        out
    }

    fn gain_db(s: EqSettings, f: f64) -> f64 {
        let mut eq = eq_with(s);
        db(amp_at(&run(&mut eq, f, 0.1), f) / 0.1)
    }

    #[test]
    fn flat_eq_is_bit_exact_bypass() {
        let mut eq = eq_with(EqSettings::default());
        let mut seed = 12345u64;
        for _ in 0..10_000 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let x = ((seed >> 11) as f64 / (1u64 << 53) as f64) * 2.0 - 1.0;
            let (l, r) = eq.process(x, -x);
            assert_eq!(l.to_bits(), x.to_bits());
            assert_eq!(r.to_bits(), (-x).to_bits());
        }
        assert!(eq.is_bypassed());
        // не синхронизированный EQ тоже прозрачен
        let mut raw = Equalizer::new();
        assert_eq!(raw.process(0.25, -0.5), (0.25, -0.5));
    }

    #[test]
    fn peaking_band_matches_design_and_measurement() {
        let mut s = EqSettings { auto_headroom: false, ..Default::default() };
        s.bands[5] = 6.0; // 1 кГц
        let g1k = gain_db(s, 1_000.0);
        assert!((g1k - 6.0).abs() < 0.1, "1k: {g1k}");
        assert!((filters_response_db(&s, 1_000.0) - 6.0).abs() < 0.05);
        let g100 = gain_db(s, 100.0);
        assert!(g100.abs() < 0.2, "100: {g100}");
        // теория == практика на соседней частоте
        let g1500 = gain_db(s, 1_500.0);
        assert!((g1500 - filters_response_db(&s, 1_500.0)).abs() < 0.05, "{g1500}");
        // срез
        s.bands[5] = -9.0;
        assert!((gain_db(s, 1_000.0) + 9.0).abs() < 0.1);
    }

    #[test]
    fn bass_shelf_and_treble_shelf() {
        let s = EqSettings { bass_db: 9.0, bass_hz: 100.0, auto_headroom: false, ..Default::default() };
        let g40 = gain_db(s, 40.0);
        assert!(g40 > 7.5 && g40 < 9.2, "40 Гц: {g40}");
        assert!(gain_db(s, 3_000.0).abs() < 0.2);
        let g60 = gain_db(s, 60.0);
        assert!((g60 - filters_response_db(&s, 60.0)).abs() < 0.05);
        let t = EqSettings { treble_db: 6.0, auto_headroom: false, ..Default::default() };
        let g16 = gain_db(t, 16_000.0);
        assert!(g16 > 5.0 && g16 < 6.3, "16k: {g16}");
        assert!(gain_db(t, 200.0).abs() < 0.1);
    }

    #[test]
    fn hpf_protects_small_speaker() {
        let s = EqSettings { hpf_hz: 80.0, ..Default::default() };
        assert!(gain_db(s, 30.0) < -12.0);
        assert!(gain_db(s, 1_000.0).abs() < 0.05);
        assert_eq!(auto_headroom_db(&s), 0.0, "срез не требует запаса");
        // ниже 10 Гц = выключено
        assert_eq!(EqSettings { hpf_hz: 3.0, ..Default::default() }.sanitized().hpf_hz, 0.0);
    }

    #[test]
    fn auto_headroom_cancels_peak_boost() {
        let mut s = EqSettings::default();
        s.bands[2] = 12.0; // 125 Гц
        let h = auto_headroom_db(&s);
        assert!((h + 12.0).abs() < 0.3, "headroom {h}");
        let g125 = gain_db(s, 125.0);
        assert!(g125.abs() < 0.3, "125 Гц с авто-запасом: {g125}");
        let g2k = gain_db(s, 2_000.0);
        assert!((g2k - h).abs() < 0.3, "середина опускается на запас: {g2k}");
        // ручное предусиление складывается с авто-запасом
        let s2 = EqSettings { preamp_db: 3.0, ..s };
        assert!((gain_db(s2, 125.0) - 3.0).abs() < 0.3);
        // выключенный EQ — никакого запаса
        assert_eq!(auto_headroom_db(&EqSettings { enabled: false, ..s }), 0.0);
    }

    #[test]
    fn virtual_bass_creates_audible_harmonics() {
        let s = EqSettings { virtual_bass: 1.0, auto_headroom: false, ..Default::default() };
        let mut eq = eq_with(s);
        let y = run(&mut eq, 50.0, 0.3);
        let h2 = amp_at(&y, 100.0);
        let h4 = amp_at(&y, 200.0);
        assert!(h2 > 0.04, "2-я гармоника {h2}");
        assert!(h4 > 0.003, "4-я гармоника {h4}");
        // фундаментал сохраняется
        assert!((amp_at(&y, 50.0) - 0.3).abs() < 0.06);
        // без VB гармоник нет
        let mut clean = eq_with(EqSettings { auto_headroom: false, ..Default::default() });
        assert!(amp_at(&run(&mut clean, 50.0, 0.3), 100.0) < 1e-9);
        // уровне-независимость: в 10 раз тише -> гармоника в 10 раз тише
        let mut q = eq_with(s);
        let h2q = amp_at(&run(&mut q, 50.0, 0.03), 100.0);
        assert!((h2 / h2q - 10.0).abs() < 0.5, "{h2} vs {h2q}");
    }

    #[test]
    fn live_changes_are_click_free() {
        let ctl = EqControl::new(EqSettings { auto_headroom: false, ..Default::default() });
        let mut eq = Equalizer::new();
        eq.sync(&ctl);
        let f = 200.0;
        let mut prev = 0.0f64;
        let mut max_trans = 0.0f64;
        let mut max_steady = 0.0f64;
        for n in 0..SR * 2 {
            if n == SR / 4 {
                let mut s = EqSettings { auto_headroom: false, bass_db: 12.0, bass_hz: 150.0, hpf_hz: 120.0, ..Default::default() };
                s.bands[3] = 12.0;
                ctl.set(s);
                assert!(eq.sync(&ctl));
                assert!(!eq.sync(&ctl), "повторной загрузки нет");
            }
            let (y, _) = eq.process(sine(f, 0.25, n), 0.0);
            let d = (y - prev).abs();
            prev = y;
            if n > SR / 4 && n < SR / 2 {
                max_trans = max_trans.max(d);
            } else if n > SR {
                max_steady = max_steady.max(d);
            }
        }
        assert!(max_steady > 0.0);
        assert!(max_trans <= max_steady * 1.25, "щелчок: переход {max_trans} vs установившийся {max_steady}");
    }

    #[test]
    fn disabling_ramps_back_to_exact_bypass() {
        let mut s = EqSettings { bass_db: 6.0, virtual_bass: 0.5, hpf_hz: 60.0, ..Default::default() };
        s.bands[4] = 5.0;
        let ctl = EqControl::new(s);
        let mut eq = Equalizer::new();
        eq.sync(&ctl);
        for n in 0..SR / 4 {
            eq.process(sine(300.0, 0.2, n), 0.0);
        }
        assert!(!eq.is_bypassed());
        ctl.set(EqSettings { enabled: false, ..s });
        eq.sync(&ctl);
        for n in 0..SR / 2 {
            eq.process(sine(300.0, 0.2, n), 0.0);
        }
        assert!(eq.is_bypassed());
        assert_eq!(eq.preamp(), 1.0);
        for n in 0..1000 {
            let x = sine(440.0, 0.3, n);
            assert_eq!(eq.process(x, x).0.to_bits(), x.to_bits());
        }
    }

    #[test]
    fn settings_sanitize_and_serde() {
        let mut bad = EqSettings { preamp_db: 99.0, bass_db: -5.0, bass_hz: f64::NAN, treble_db: -40.0, hpf_hz: 1_000.0, virtual_bass: 7.0, ..Default::default() };
        bad.bands[0] = f64::INFINITY;
        bad.bands[9] = -100.0;
        let s = bad.sanitized();
        assert_eq!(s.preamp_db, PREAMP_MAX_DB);
        assert_eq!(s.bass_db, 0.0);
        assert_eq!(s.bass_hz, BASS_DEFAULT_HZ);
        assert_eq!(s.treble_db, -TREBLE_LIMIT_DB);
        assert_eq!(s.hpf_hz, HPF_MAX_HZ);
        assert_eq!(s.virtual_bass, 1.0);
        assert_eq!(s.bands[0], 0.0);
        assert_eq!(s.bands[9], -BAND_LIMIT_DB);
        let j = serde_json::to_string(&s).expect("ser");
        let back: EqSettings = serde_json::from_str(&j).expect("de");
        assert_eq!(back, s);
        let partial: EqSettings = serde_json::from_str(r#"{"bass_db":5}"#).expect("partial");
        assert_eq!(partial.bass_db, 5.0);
        assert!(partial.enabled && partial.auto_headroom);
        assert!(serde_json::from_str::<EqSettings>(r#"{"bands":[1,2,3]}"#).is_err());
        assert!(EqSettings::default().is_flat());
    }

    #[test]
    fn presets_are_valid_and_never_boost_past_headroom() {
        let ps = builtin_presets();
        assert!(ps.len() >= 10);
        let mut ids: Vec<&str> = ps.iter().map(|p| p.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), ps.len(), "id уникальны");
        assert!(ps[0].settings.is_flat());
        for p in &ps {
            assert_eq!(p.settings.sanitized(), p.settings, "{} вне диапазонов", p.id);
            // без нелинейного VB: реальный подъём на любой полосе <= 0 дБ (+погрешность)
            let s = EqSettings { virtual_bass: 0.0, ..p.settings };
            for f in BAND_FREQS.iter().copied().chain([s.bass_hz]) {
                let g = gain_db(s, f.round());
                assert!(g < 0.3, "{}: {f} Гц = {g:+.2} дБ", p.id);
            }
        }
        let v = presets_json();
        assert_eq!(v.as_array().map(|a| a.len()), Some(ps.len()));
        assert_eq!(v[1]["settings"]["bands"].as_array().map(|a| a.len()), Some(BANDS));
    }

    #[test]
    fn control_generation_and_snapshot() {
        let ctl = EqControl::default();
        let mut seen = 0;
        assert!(ctl.try_load(&mut seen).is_some());
        assert!(ctl.try_load(&mut seen).is_none());
        let applied = ctl.set(EqSettings { bass_db: 50.0, ..Default::default() });
        assert_eq!(applied.bass_db, BASS_MAX_DB);
        let (s, h) = ctl.try_load(&mut seen).expect("new gen");
        assert_eq!(s.bass_db, BASS_MAX_DB);
        assert!(h < -10.0);
        assert_eq!(ctl.settings(), applied);

        let flat = snapshot_json(&EqSettings::default(), 64);
        assert_eq!(flat["curve"].as_array().map(|a| a.len()), Some(64));
        assert!(flat["curve"].as_array().into_iter().flatten().all(|v| v.as_f64() == Some(0.0)));
        assert_eq!(flat["headroom_db"], 0.0);
        let mut b = EqSettings::default();
        b.bands[5] = 6.0;
        let snap = snapshot_json(&EqSettings { enabled: false, ..b }, 96);
        assert!(snap["peak_db"].as_f64().unwrap_or(0.0) > 5.9, "кривая видна и при выключенном EQ");
        assert_eq!(snap["effective_preamp_db"], 0.0);
        let fr = curve_freqs(96);
        assert!((fr[0] - 20.0).abs() < 1e-9 && (fr[95] - 20_000.0).abs() < 1e-6);
    }
}
