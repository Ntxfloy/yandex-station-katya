//! `KatyaEngine` — единое ядро: владеет [`KastStreamer`], [`StationApiClient`], [`DiscoveryConfig`],
//! аудио-конвейером и метриками; запускает self-healing монитор связи со Станцией.
//!
//! Self-healing: монитор опрашивает `/api/status` (по умолчанию раз в 2 с). 3 ошибки подряд
//! (роутер перезагрузился и выдал другой IP) или сигнал Android о смене Wi-Fi -> фоновый
//! перескан -> атомарное обновление цели для API и UDP-стрима (без перезапуска захвата).
//! При потере HTTP цель НЕ сбрасывается: если Станция просто занята (TTS/LLM), звук продолжает идти.

use crate::api::{self, ApiError, ConfigUpdate, StationApiClient, StationStatus};
use crate::discovery::{self, DiscoveryConfig, DiscoveryInput, FoundStation};
use crate::dsp::DspParams;
use crate::eq::{self, EqSettings};
use crate::pipeline::{AudioPipeline, SampleFormat};
use crate::protocol::{PacketBuilder, TestChord, DEFAULT_HTTP_PORT, DEFAULT_UDP_PORT, PACKET_DURATION_US};
use crate::streamer::{KastStreamer, StationTarget, StreamMetrics, Target};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io;
use std::net::{Ipv4Addr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, TryLockError, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Начальная конфигурация (JSON из Kotlin).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineConfig {
    pub last_ip: String,
    pub http_port: u16,
    pub udp_port: u16,
    pub fixed_gain: f64,
    pub auto_gain: bool,
    pub poll_interval_ms: u64,
    /// Сохранённые настройки эквалайзера.
    pub eq: EqSettings,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            last_ip: String::new(),
            http_port: DEFAULT_HTTP_PORT,
            udp_port: DEFAULT_UDP_PORT,
            fixed_gain: 1.0,
            auto_gain: false,
            poll_interval_ms: 2000,
            eq: EqSettings::default(),
        }
    }
}

/// Локальный интерфейс от Android (`LinkProperties` / `NetworkInterface`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NetInterface {
    pub ip: String,
    #[serde(default)]
    pub prefix: u8,
}

pub const CONN_IDLE: u8 = 0;
pub const CONN_SEARCHING: u8 = 1;
pub const CONN_CONNECTED: u8 = 2;
pub const CONN_LOST: u8 = 3;
pub const CONN_NO_NETWORK: u8 = 4;

pub fn conn_name(c: u8) -> &'static str {
    match c {
        CONN_SEARCHING => "searching",
        CONN_CONNECTED => "connected",
        CONN_LOST => "lost",
        CONN_NO_NETWORK => "no_network",
        _ => "idle",
    }
}

/// Число ошибок подряд до автоматического перескана.
pub const FAILURES_BEFORE_RESCAN: u32 = 3;
/// Размер массива метрик для `nativeReadMetrics`.
pub const METRICS_LEN: usize = 16;

/// Индексы массива метрик (должны совпадать с `Metrics.kt`).
pub mod metric {
    pub const PACKETS_SENT: usize = 0;
    pub const PACKETS_DROPPED: usize = 1;
    pub const PACKETS_GATED: usize = 2;
    pub const FRAMES_IN: usize = 3;
    pub const IN_PEAK_MICRO: usize = 4;
    pub const OUT_PEAK_MICRO: usize = 5;
    pub const GAIN_MILLI: usize = 6;
    pub const IS_SILENT: usize = 7;
    pub const STREAMING: usize = 8;
    pub const TONE: usize = 9;
    pub const CONN: usize = 10;
    pub const SEND_ERRORS: usize = 11;
    pub const TARGET_IP: usize = 12;
    pub const UDP_PORT: usize = 13;
    pub const LAST_ERRNO: usize = 14;
    pub const AUTO_GAIN: usize = 15;
}

#[derive(Debug, Default, Clone, Copy)]
struct Wake {
    check: bool,
    network_changed: bool,
    rescan: bool,
}

impl Wake {
    fn any(&self) -> bool {
        self.check || self.network_changed || self.rescan
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn to_value<T: Serialize>(t: T) -> Value {
    serde_json::to_value(t).unwrap_or(Value::Null)
}

pub fn ok_envelope(data: Value) -> String {
    json!({ "ok": true, "data": data }).to_string()
}

pub fn err_envelope(msg: impl std::fmt::Display) -> String {
    json!({ "ok": false, "error": msg.to_string() }).to_string()
}

pub struct KatyaEngine {
    target: Arc<Target>,
    api: StationApiClient,
    streamer: KastStreamer,
    metrics: Arc<StreamMetrics>,
    params: DspParams,
    pipeline: Mutex<AudioPipeline>,
    discovery_cfg: Mutex<DiscoveryConfig>,
    interfaces: Mutex<Vec<(Ipv4Addr, u8)>>,
    network_known: AtomicBool,
    wifi_connected: AtomicBool,
    last_known: Mutex<Option<Ipv4Addr>>,
    status: Mutex<Option<(StationStatus, Instant)>>,
    conn: AtomicU8,
    failures: AtomicU32,
    scanning: AtomicBool,
    scan_gen: AtomicU64,
    last_error: Mutex<String>,
    last_scan_ms: AtomicU64,
    scan_lock: Mutex<()>,
    wake: Mutex<Wake>,
    wake_cv: Condvar,
    monitor_active: AtomicBool,
    shutdown: AtomicBool,
    monitor: Mutex<Option<JoinHandle<()>>>,
    poll_ms: AtomicU64,
    streaming: AtomicBool,
    tone_active: AtomicBool,
    default_http: u16,
    default_udp: u16,
}

impl KatyaEngine {
    /// Создать ядро и запустить монитор.
    pub fn new(cfg: EngineConfig) -> io::Result<Arc<Self>> {
        let http = if cfg.http_port == 0 { DEFAULT_HTTP_PORT } else { cfg.http_port };
        let udp = if cfg.udp_port == 0 { DEFAULT_UDP_PORT } else { cfg.udp_port };
        let target = Arc::new(Target::new());
        let metrics = Arc::new(StreamMetrics::new());
        let streamer = KastStreamer::new(target.clone(), metrics.clone())?;
        let params = DspParams::new(cfg.fixed_gain, cfg.auto_gain);
        params.eq.set(cfg.eq);
        metrics.set_gain(params.gain());
        let mut conn = CONN_IDLE;
        let mut last_known = None;
        if let Ok(ip) = cfg.last_ip.trim().parse::<Ipv4Addr>() {
            if !ip.is_unspecified() {
                target.set(StationTarget::new(ip, http, udp));
                last_known = Some(ip);
                conn = CONN_SEARCHING;
            }
        }
        let dcfg = DiscoveryConfig { http_port: http, udp_port: udp, ..DiscoveryConfig::default() };
        let eng = Arc::new(Self {
            api: StationApiClient::new(target.clone()),
            target,
            streamer,
            metrics,
            pipeline: Mutex::new(AudioPipeline::new(params.gain(), params.auto_gain())),
            params,
            discovery_cfg: Mutex::new(dcfg),
            interfaces: Mutex::new(Vec::new()),
            network_known: AtomicBool::new(false),
            wifi_connected: AtomicBool::new(false),
            last_known: Mutex::new(last_known),
            status: Mutex::new(None),
            conn: AtomicU8::new(conn),
            failures: AtomicU32::new(0),
            scanning: AtomicBool::new(false),
            scan_gen: AtomicU64::new(0),
            last_error: Mutex::new(String::new()),
            last_scan_ms: AtomicU64::new(0),
            scan_lock: Mutex::new(()),
            wake: Mutex::new(Wake { check: true, ..Wake::default() }),
            wake_cv: Condvar::new(),
            monitor_active: AtomicBool::new(true),
            shutdown: AtomicBool::new(false),
            monitor: Mutex::new(None),
            poll_ms: AtomicU64::new(cfg.poll_interval_ms.clamp(500, 30_000)),
            streaming: AtomicBool::new(false),
            tone_active: AtomicBool::new(false),
            default_http: http,
            default_udp: udp,
        });
        let weak = Arc::downgrade(&eng);
        let handle = thread::Builder::new().name("katya-monitor".into()).stack_size(256 * 1024).spawn(move || monitor_loop(weak))?;
        *lock(&eng.monitor) = Some(handle);
        log::info!("KatyaEngine запущен (http={http}, udp={udp})");
        Ok(eng)
    }

    /// Остановить монитор, сканы и тест-тон (идемпотентно).
    pub fn shutdown(&self) {
        self.shutdown.store(true, Ordering::Release);
        self.streaming.store(false, Ordering::Release);
        self.notify(|w| w.check = true);
        let h = lock(&self.monitor).take();
        if let Some(h) = h {
            if h.thread().id() != thread::current().id() {
                let _ = h.join();
            }
        }
    }

    fn notify(&self, f: impl FnOnce(&mut Wake)) {
        let mut w = lock(&self.wake);
        f(&mut w);
        self.wake_cv.notify_all();
    }

    fn set_conn(&self, c: u8) {
        self.conn.store(c, Ordering::Release);
    }

    pub fn conn(&self) -> u8 {
        self.conn.load(Ordering::Acquire)
    }

    fn set_error(&self, e: impl std::fmt::Display) {
        *lock(&self.last_error) = e.to_string();
    }

    pub fn target(&self) -> Option<StationTarget> {
        self.target.get()
    }

    pub fn metrics(&self) -> &StreamMetrics {
        &self.metrics
    }

    pub fn params(&self) -> &DspParams {
        &self.params
    }

    // ------------------------------------------------------------------ сеть / цель

    pub fn socket_fd(&self) -> i32 {
        self.streamer.raw_fd()
    }

    pub fn recreate_socket(&self) -> Result<i32, String> {
        self.streamer.recreate_socket().map_err(|e| e.to_string())
    }

    /// Ручная установка IP/портов. Цель применяется сразу (даже если API не отвечает —
    /// UDP-звук может работать и без веб-панели), затем быстрая проверка.
    pub fn set_target_manual(&self, ip: &str, http_port: u16, udp_port: u16) -> Result<Value, String> {
        let ip: Ipv4Addr = ip.trim().parse().map_err(|_| format!("некорректный IPv4: '{}'", ip.trim()))?;
        if ip.is_unspecified() || ip.is_broadcast() || ip.is_multicast() {
            return Err(format!("адрес {ip} не может быть Станцией"));
        }
        let http = if http_port == 0 { self.default_http } else { http_port };
        let udp = if udp_port == 0 { self.default_udp } else { udp_port };
        let t = StationTarget::new(ip, http, udp);
        self.target.set(t);
        *lock(&self.last_known) = Some(ip);
        {
            let mut d = lock(&self.discovery_cfg);
            d.http_port = http;
            d.udp_port = udp;
        }
        self.failures.store(0, Ordering::Relaxed);
        *lock(&self.status) = None;
        self.set_conn(CONN_SEARCHING);
        let to = Duration::from_millis(1500);
        let verdict = match discovery::probe_station(ip, http, to, to) {
            Ok(st) => {
                self.on_status_ok(t, st.clone());
                json!({ "verified": true, "ip": ip.to_string(), "http_port": http, "udp_port": self.target.get().map(|t| t.udp_port).unwrap_or(udp), "status": to_value(st) })
            }
            Err(e) => {
                self.set_error(&e);
                json!({ "verified": false, "ip": ip.to_string(), "http_port": http, "udp_port": udp, "error": e.to_string() })
            }
        };
        self.notify(|w| w.check = true);
        Ok(verdict)
    }

    /// Android сообщает текущие локальные IPv4 (Wi-Fi первым) и факт наличия Wi-Fi.
    pub fn set_network(&self, interfaces_json: &str, wifi_connected: bool) -> Result<usize, String> {
        let list: Vec<NetInterface> = if interfaces_json.trim().is_empty() {
            Vec::new()
        } else {
            serde_json::from_str(interfaces_json).map_err(|e| format!("interfaces json: {e}"))?
        };
        let parsed: Vec<(Ipv4Addr, u8)> = list
            .iter()
            .filter_map(|n| n.ip.trim().parse::<Ipv4Addr>().ok().map(|ip| (ip, n.prefix)))
            .filter(|(ip, _)| !ip.is_unspecified() && !ip.is_broadcast())
            .collect();
        let n = parsed.len();
        let changed = {
            let mut cur = lock(&self.interfaces);
            let changed = *cur != parsed || self.wifi_connected.load(Ordering::Relaxed) != wifi_connected;
            *cur = parsed;
            changed
        };
        self.network_known.store(true, Ordering::Release);
        self.wifi_connected.store(wifi_connected, Ordering::Release);
        if n == 0 && !wifi_connected {
            self.set_conn(CONN_NO_NETWORK);
        }
        if changed {
            log::info!("Сеть изменилась: wifi={wifi_connected}, интерфейсов={n}");
            self.failures.store(0, Ordering::Relaxed);
            self.notify(|w| w.network_changed = true);
        }
        Ok(n)
    }

    fn has_network(&self) -> bool {
        if !self.network_known.load(Ordering::Acquire) {
            return true; // ПК/тесты: Android ещё ничего не сообщил
        }
        self.wifi_connected.load(Ordering::Acquire) || !lock(&self.interfaces).is_empty()
    }

    pub fn set_monitor_active(&self, active: bool) {
        let was = self.monitor_active.swap(active, Ordering::AcqRel);
        if active && !was {
            self.notify(|w| w.check = true);
        }
    }

    pub fn set_poll_interval(&self, ms: u64) {
        self.poll_ms.store(ms.clamp(500, 30_000), Ordering::Relaxed);
    }

    /// Запасной вариант без данных от Android: локальный IP по маршруту по умолчанию
    /// (UDP `connect` не отправляет ни одного пакета), маска /24.
    fn fallback_interfaces() -> Vec<(Ipv4Addr, u8)> {
        let probe = || -> Option<Ipv4Addr> {
            let s = UdpSocket::bind("0.0.0.0:0").ok()?;
            s.connect("192.168.0.1:9").ok()?;
            match s.local_addr().ok()? {
                std::net::SocketAddr::V4(a) if !a.ip().is_unspecified() => Some(*a.ip()),
                _ => None,
            }
        };
        probe().map(|ip| vec![(ip, 24)]).unwrap_or_default()
    }

    fn discovery_input(&self) -> DiscoveryInput {
        let mut interfaces = lock(&self.interfaces).clone();
        if interfaces.is_empty() && !self.network_known.load(Ordering::Acquire) {
            interfaces = Self::fallback_interfaces();
        }
        let last_known = self.target.get().map(|t| t.ip).or(*lock(&self.last_known));
        DiscoveryInput { last_known, interfaces }
    }

    fn run_discovery(&self) -> Result<FoundStation, String> {
        self.scanning.store(true, Ordering::Release);
        let prev = self.conn();
        if prev != CONN_CONNECTED {
            self.set_conn(CONN_SEARCHING);
        }
        let input = self.discovery_input();
        let cfg = lock(&self.discovery_cfg).clone();
        let t0 = Instant::now();
        let res = discovery::discover(&input, &cfg, &self.shutdown);
        self.last_scan_ms.store(t0.elapsed().as_millis() as u64, Ordering::Relaxed);
        self.scan_gen.fetch_add(1, Ordering::AcqRel);
        self.scanning.store(false, Ordering::Release);
        match res {
            Ok(found) => {
                self.apply_found(&found);
                Ok(found)
            }
            Err(e) => {
                self.set_error(&e);
                self.set_conn(if matches!(e, discovery::DiscoveryError::NoNetwork) { CONN_NO_NETWORK } else { CONN_LOST });
                Err(e.to_string())
            }
        }
    }

    fn apply_found(&self, f: &FoundStation) {
        let Ok(ip) = f.ip.parse::<Ipv4Addr>() else { return };
        let old = self.target.get();
        let t = StationTarget::new(ip, f.http_port, f.udp_port);
        self.target.set(t);
        *lock(&self.last_known) = Some(ip);
        *lock(&self.status) = Some((f.status.clone(), Instant::now()));
        self.failures.store(0, Ordering::Relaxed);
        self.set_error("");
        self.set_conn(CONN_CONNECTED);
        if old.map(|o| o.ip) != Some(ip) {
            log::info!("Цель переключена на лету: {:?} -> {ip}:{}", old.map(|o| o.ip), f.udp_port);
        }
    }

    fn on_status_ok(&self, t: StationTarget, st: StationStatus) {
        if st.pc_audio.port > 0 && st.pc_audio.port <= u16::MAX as i64 && st.pc_audio.port as u16 != t.udp_port {
            self.streamer.update_target(t.ip, st.pc_audio.port as u16);
        }
        *lock(&self.last_known) = Some(t.ip);
        *lock(&self.status) = Some((st, Instant::now()));
        self.failures.store(0, Ordering::Relaxed);
        self.set_conn(CONN_CONNECTED);
    }

    /// Нажатие «Найти Станцию»: блокирующий полный поиск (звать с фонового потока).
    pub fn discover_now(&self) -> Result<FoundStation, String> {
        let gen = self.scan_gen.load(Ordering::Acquire);
        let _g = lock(&self.scan_lock);
        // если монитор только что завершил свой скан успешно — не сканируем второй раз
        if self.scan_gen.load(Ordering::Acquire) != gen && self.conn() == CONN_CONNECTED {
            if let (Some(t), Some((st, _))) = (self.target.get(), lock(&self.status).clone()) {
                return Ok(FoundStation {
                    ip: t.ip.to_string(),
                    http_port: t.http_port,
                    udp_port: t.udp_port,
                    status: st,
                    elapsed_ms: self.last_scan_ms.load(Ordering::Relaxed),
                    probed_hosts: 0,
                    from_cache: true,
                });
            }
        }
        self.run_discovery()
    }

    fn auto_rescan(&self) {
        let _g = match self.scan_lock.try_lock() {
            Ok(g) => g,
            Err(TryLockError::Poisoned(p)) => p.into_inner(),
            Err(TryLockError::WouldBlock) => return,
        };
        log::info!("Self-healing: фоновый перескан Станции");
        let _ = self.run_discovery();
    }

    // ------------------------------------------------------------------ монитор

    fn wait_tick(&self) -> Wake {
        let active = self.monitor_active.load(Ordering::Acquire) || self.streaming.load(Ordering::Acquire);
        let ms = if active { self.poll_ms.load(Ordering::Relaxed) } else { 30_000 };
        let mut g = lock(&self.wake);
        if !g.any() {
            g = match self.wake_cv.wait_timeout(g, Duration::from_millis(ms)) {
                Ok((g, _)) => g,
                Err(p) => p.into_inner().0,
            };
        }
        std::mem::take(&mut *g)
    }

    fn monitor_tick(&self, wake: Wake, next_rescan: &mut Instant, backoff: &mut Duration) {
        let active = self.monitor_active.load(Ordering::Acquire) || self.streaming.load(Ordering::Acquire);
        if !active && !wake.any() {
            return;
        }
        if wake.rescan || wake.network_changed {
            *next_rescan = Instant::now();
            *backoff = Duration::from_secs(4);
        }
        if !self.has_network() {
            self.set_conn(CONN_NO_NETWORK);
            self.set_error("Нет Wi-Fi сети");
            return;
        }
        let now = Instant::now();
        let Some(t) = self.target.get() else {
            if now >= *next_rescan {
                self.auto_rescan();
                *next_rescan = Instant::now() + *backoff;
                *backoff = (*backoff * 2).min(Duration::from_secs(30));
            }
            return;
        };
        let to = Duration::from_millis(1500);
        match discovery::probe_station(t.ip, t.http_port, Duration::from_millis(800), to) {
            Ok(st) => {
                self.on_status_ok(t, st);
                *backoff = Duration::from_secs(4);
            }
            Err(e) => {
                let f = self.failures.fetch_add(1, Ordering::AcqRel) + 1;
                self.set_error(e);
                let need = f >= FAILURES_BEFORE_RESCAN || wake.network_changed || wake.rescan || self.conn() != CONN_CONNECTED;
                if need && now >= *next_rescan {
                    self.auto_rescan();
                    if self.conn() == CONN_CONNECTED {
                        *backoff = Duration::from_secs(4);
                    } else {
                        *next_rescan = Instant::now() + *backoff;
                        *backoff = (*backoff * 2).min(Duration::from_secs(30));
                    }
                } else if f >= FAILURES_BEFORE_RESCAN {
                    self.set_conn(CONN_LOST);
                }
            }
        }
    }

    /// Принудительно проверить связь/пересканировать в фоне.
    pub fn request_rescan(&self) {
        self.notify(|w| w.rescan = true);
    }

    // ------------------------------------------------------------------ аудио

    pub fn stream_start(&self) {
        let mut p = lock(&self.pipeline);
        p.reset(self.params.gain(), self.params.auto_gain());
        drop(p);
        self.metrics.reset_counters();
        self.streaming.store(true, Ordering::Release);
        self.notify(|w| w.check = true);
        log::info!("Стрим запущен -> {:?}", self.target.get());
    }

    pub fn stream_stop(&self) {
        self.streaming.store(false, Ordering::Release);
        self.metrics.is_silent.store(false, Ordering::Relaxed);
        log::info!("Стрим остановлен: sent={}, dropped={}", self.metrics.packets_sent.load(Ordering::Relaxed), self.metrics.packets_dropped.load(Ordering::Relaxed));
    }

    pub fn is_streaming(&self) -> bool {
        self.streaming.load(Ordering::Acquire)
    }

    /// Горячий путь: сырые байты из DirectByteBuffer -> UDP. Возвращает число ушедших пакетов
    /// (0 — накапливаем / тишина / идёт тест-тон; < 0 — ошибка формата). Без heap-аллокаций.
    pub fn push_audio(&self, bytes: &[u8], is_float: bool, src_rate: u32, src_ch: usize) -> i32 {
        if !self.streaming.load(Ordering::Acquire) {
            return 0;
        }
        let fmt = if is_float { SampleFormat::F32 } else { SampleFormat::I16 };
        if self.tone_active.load(Ordering::Acquire) {
            let fb = fmt.bytes() * src_ch.max(1);
            self.metrics.frames_in.fetch_add((bytes.len() / fb) as u64, Ordering::Relaxed);
            return 0;
        }
        let mut sent = 0i32;
        let res = {
            let mut p = lock(&self.pipeline);
            p.push(bytes, fmt, src_rate, src_ch, &self.params, |b| {
                if self.streamer.send_packet(b) {
                    sent += 1;
                }
            })
        };
        match res {
            Ok(st) => {
                let m = &self.metrics;
                m.frames_in.fetch_add(st.frames_in, Ordering::Relaxed);
                if st.packets_gated > 0 {
                    m.packets_gated.fetch_add(st.packets_gated as u64, Ordering::Relaxed);
                }
                m.note_peaks(st.in_peak, st.out_peak);
                m.set_gain(st.gain);
                m.is_silent.store(st.silent, Ordering::Relaxed);
                sent
            }
            Err(e) => {
                self.set_error(e);
                -3
            }
        }
    }

    pub fn set_gain(&self, g: f64) -> f64 {
        let g = self.params.set_gain(g);
        if !self.params.auto_gain() {
            self.metrics.set_gain(g);
        }
        g
    }

    pub fn set_auto_gain(&self, on: bool) {
        self.params.set_auto_gain(on);
    }

    /// Тестовый аккорд 0.6 с в фоновом потоке (живой захват на это время приглушается).
    pub fn play_test_tone(self: &Arc<Self>) -> Result<(), String> {
        if self.target.get().is_none() {
            return Err("Станция не выбрана — сначала найдите её".into());
        }
        if self.tone_active.swap(true, Ordering::AcqRel) {
            return Err("Тест звука уже идёт".into());
        }
        let eng = Arc::clone(self);
        let r = thread::Builder::new().name("katya-tone".into()).stack_size(128 * 1024).spawn(move || {
            eng.tone_worker();
            eng.tone_active.store(false, Ordering::Release);
        });
        if let Err(e) = r {
            self.tone_active.store(false, Ordering::Release);
            return Err(format!("не удалось запустить тест: {e}"));
        }
        Ok(())
    }

    fn tone_worker(&self) {
        const PREBUFFER: u64 = 4; // 20 мс вперёд, как Go-передатчик (спит 4.8 мс на 5 мс звука)
        let gain = self.params.gain();
        let mut chord = TestChord::new();
        let mut b = PacketBuilder::new();
        let start = Instant::now();
        let mut idx: u64 = 0;
        while let Some(peak) = chord.fill_packet(&mut b, gain) {
            if self.shutdown.load(Ordering::Relaxed) {
                break;
            }
            if idx >= PREBUFFER {
                let due = start + Duration::from_micros(PACKET_DURATION_US * (idx - PREBUFFER));
                let now = Instant::now();
                if due > now {
                    thread::sleep(due - now);
                }
            }
            self.streamer.send_packet(&mut b);
            self.metrics.note_peaks(peak, peak);
            idx += 1;
        }
        log::info!("Тестовый аккорд отправлен: {idx} пакетов");
    }

    /// Метрики в предвыделенный массив (без аллокаций). Пики сбрасываются при чтении.
    pub fn read_metrics(&self, out: &mut [i64]) -> usize {
        use metric::*;
        let m = &self.metrics;
        let mut v = [0i64; METRICS_LEN];
        v[PACKETS_SENT] = m.packets_sent.load(Ordering::Relaxed) as i64;
        v[PACKETS_DROPPED] = m.packets_dropped.load(Ordering::Relaxed) as i64;
        v[PACKETS_GATED] = m.packets_gated.load(Ordering::Relaxed) as i64;
        v[FRAMES_IN] = m.frames_in.load(Ordering::Relaxed) as i64;
        v[IN_PEAK_MICRO] = (m.take_in_peak() as f64 * 1e6) as i64;
        v[OUT_PEAK_MICRO] = (m.take_out_peak() as f64 * 1e6) as i64;
        v[GAIN_MILLI] = (m.gain() as f64 * 1000.0).round() as i64;
        v[IS_SILENT] = m.is_silent.load(Ordering::Relaxed) as i64;
        v[STREAMING] = self.streaming.load(Ordering::Relaxed) as i64;
        v[TONE] = self.tone_active.load(Ordering::Relaxed) as i64;
        v[CONN] = self.conn() as i64;
        v[SEND_ERRORS] = m.send_errors.load(Ordering::Relaxed) as i64;
        if let Some(t) = self.target.get() {
            v[TARGET_IP] = u32::from(t.ip) as i64;
            v[UDP_PORT] = t.udp_port as i64;
        }
        v[LAST_ERRNO] = m.last_errno.load(Ordering::Relaxed) as i64;
        v[AUTO_GAIN] = self.params.auto_gain() as i64;
        let n = out.len().min(METRICS_LEN);
        out[..n].copy_from_slice(&v[..n]);
        n
    }

    /// Снимок состояния для UI (JSON).
    pub fn state_json(&self) -> String {
        let t = self.target.get();
        let (status, age) = match &*lock(&self.status) {
            Some((s, at)) => (to_value(s), at.elapsed().as_millis() as u64),
            None => (Value::Null, 0),
        };
        let ifaces: Vec<String> = lock(&self.interfaces).iter().map(|(ip, p)| format!("{ip}/{p}")).collect();
        json!({
            "conn": conn_name(self.conn()),
            "ip": t.map(|t| t.ip.to_string()).unwrap_or_default(),
            "http_port": t.map(|t| t.http_port).unwrap_or(self.default_http),
            "udp_port": t.map(|t| t.udp_port).unwrap_or(self.default_udp),
            "failures": self.failures.load(Ordering::Relaxed),
            "scanning": self.scanning.load(Ordering::Relaxed),
            "last_error": lock(&self.last_error).clone(),
            "last_scan_ms": self.last_scan_ms.load(Ordering::Relaxed),
            "status": status,
            "status_age_ms": age,
            "streaming": self.streaming.load(Ordering::Relaxed),
            "tone": self.tone_active.load(Ordering::Relaxed),
            "silent": self.metrics.is_silent.load(Ordering::Relaxed),
            "packets_sent": self.metrics.packets_sent.load(Ordering::Relaxed),
            "monitor": self.monitor_active.load(Ordering::Relaxed),
            "wifi": self.wifi_connected.load(Ordering::Relaxed),
            "interfaces": ifaces,
            "gain": self.params.gain(),
            "auto_gain": self.params.auto_gain(),
        })
        .to_string()
    }

    // ------------------------------------------------------------------ API-диспетчер для JNI

    /// Универсальный вызов API Станции: `method` + JSON-аргумент -> JSON-конверт
    /// `{"ok":true,"data":...}` или `{"ok":false,"error":"..."}`.
    pub fn api_dispatch(&self, method: &str, arg: &str) -> String {
        let arg: Value = if arg.trim().is_empty() {
            Value::Object(Default::default())
        } else {
            match serde_json::from_str(arg) {
                Ok(v) => v,
                Err(e) => return err_envelope(format!("некорректный JSON аргумента: {e}")),
            }
        };
        let s = |k: &str| arg.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let b = |k: &str| arg.get(k).and_then(Value::as_bool).unwrap_or(false);
        let i = |k: &str| arg.get(k).and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f.round() as i64)));

        let res: Result<Value, ApiError> = match method {
            "status" => self.api.status().map(|st| {
                if let Some(t) = self.target.get() {
                    if st.is_katya() {
                        self.on_status_ok(t, st.clone());
                    }
                }
                to_value(st)
            }),
            "models" => self.api.models(b("refresh")).map(to_value),
            "config_get" => self.api.config().map(to_value),
            "config_set" => serde_json::from_value::<ConfigUpdate>(arg.clone())
                .map_err(|e| ApiError::InvalidArgument(format!("config: {e}")))
                .and_then(|u| self.api.set_config(&u))
                .map(to_value),
            "volume_get" => self.api.volume().map(to_value),
            "volume_set" => match i("percent") {
                Some(p) => self.api.set_volume(p).map(to_value),
                None => Err(ApiError::InvalidArgument("нужен percent".into())),
            },
            "volume_step" => {
                let d = i("delta").unwrap_or(0);
                self.api.volume().and_then(|v| self.api.set_volume((v.volume + d).clamp(0, 100))).map(to_value)
            }
            "memory_get" => self.api.memory().map(to_value),
            "memory_set" => {
                let facts: Vec<String> = arg
                    .get("facts")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                    .unwrap_or_default();
                self.api.set_memory(facts).map(to_value)
            }
            "ask" => self.api.ask(&s("query")).map(to_value),
            "say" => self.api.say(&s("text"), b("whisper")).map(to_value),
            "stop" => self.api.stop().map(to_value),
            "clear" => self.api.clear().map(to_value),
            "logs" => self.api.logs().map(Value::String),
            other => Err(ApiError::InvalidArgument(format!("неизвестный метод API: {other}"))),
        };
        match res {
            Ok(v) => ok_envelope(v),
            Err(e) => err_envelope(e),
        }
    }

    /// Эквалайзер (локально, без сети): `get` | `set` (JSON EqSettings) | `preview` | `presets`.
    /// Ответ — тот же JSON-конверт, что у [`Self::api_dispatch`].
    pub fn eq_dispatch(&self, method: &str, arg: &str) -> String {
        let parse = || -> Result<EqSettings, String> {
            if arg.trim().is_empty() {
                return Err("нужны настройки эквалайзера".into());
            }
            serde_json::from_str::<EqSettings>(arg).map_err(|e| format!("настройки EQ: {e}"))
        };
        match method {
            "get" => ok_envelope(eq::snapshot_json(&self.params.eq.settings(), eq::DEFAULT_CURVE_POINTS)),
            "set" => match parse() {
                Ok(s) => {
                    let applied = self.params.eq.set(s);
                    ok_envelope(eq::snapshot_json(&applied, eq::DEFAULT_CURVE_POINTS))
                }
                Err(e) => err_envelope(e),
            },
            "preview" => match parse() {
                Ok(s) => ok_envelope(eq::snapshot_json(&s.sanitized(), eq::DEFAULT_CURVE_POINTS)),
                Err(e) => err_envelope(e),
            },
            "presets" => ok_envelope(eq::presets_json()),
            other => err_envelope(format!("неизвестный метод EQ: {other}")),
        }
    }

    /// Прямой доступ к типизированному клиенту (Rust-потребители, тесты).
    pub fn api(&self) -> &StationApiClient {
        &self.api
    }

    /// Удобный синхронный запрос статуса по текущей цели.
    pub fn fetch_status_now(&self) -> Result<StationStatus, ApiError> {
        let t = self.target.get().ok_or(ApiError::NoTarget)?;
        api::fetch_status(t.http_addr(), Duration::from_millis(800), Duration::from_millis(1500))
    }
}

fn monitor_loop(weak: Weak<KatyaEngine>) {
    let mut next_rescan = Instant::now();
    let mut backoff = Duration::from_secs(4);
    loop {
        let Some(eng) = weak.upgrade() else { break };
        if eng.shutdown.load(Ordering::Acquire) {
            break;
        }
        let wake = eng.wait_tick();
        if eng.shutdown.load(Ordering::Acquire) {
            break;
        }
        eng.monitor_tick(wake, &mut next_rescan, &mut backoff);
    }
    log::info!("Монитор остановлен");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::tests::spawn_mock_katya;
    use crate::protocol::parse_packet;

    fn engine_with_mock() -> (Arc<KatyaEngine>, u16) {
        let addr = spawn_mock_katya(Arc::new(Mutex::new(Vec::new())));
        let eng = KatyaEngine::new(EngineConfig { http_port: addr.port(), poll_interval_ms: 500, ..Default::default() }).expect("engine");
        (eng, addr.port())
    }

    #[test]
    fn manual_target_is_verified_and_api_dispatch_works() {
        let (eng, port) = engine_with_mock();
        let v = eng.set_target_manual("127.0.0.1", port, 17788).expect("target");
        assert_eq!(v["verified"], json!(true));
        assert_eq!(eng.conn(), CONN_CONNECTED);
        let st: Value = serde_json::from_str(&eng.state_json()).expect("state");
        assert_eq!(st["conn"], "connected");
        assert_eq!(st["ip"], "127.0.0.1");
        assert_eq!(st["status"]["version"], "Katya v5.3");

        let r: Value = serde_json::from_str(&eng.api_dispatch("volume_step", r#"{"delta":10}"#)).expect("json");
        assert_eq!(r["ok"], true);
        assert_eq!(r["data"]["volume"], 55);
        let r: Value = serde_json::from_str(&eng.api_dispatch("logs", "")).expect("json");
        assert!(r["data"].as_str().unwrap_or("").contains("Katya"));
        let r: Value = serde_json::from_str(&eng.api_dispatch("ask", r#"{"query":""}"#)).expect("json");
        assert_eq!(r["ok"], false);
        let r: Value = serde_json::from_str(&eng.api_dispatch("nope", "{}")).expect("json");
        assert_eq!(r["ok"], false);
        let r: Value = serde_json::from_str(&eng.api_dispatch("status", "{bad")).expect("json");
        assert_eq!(r["ok"], false);
        assert!(eng.set_target_manual("999.1.1.1", 0, 0).is_err());
        eng.shutdown();
    }

    #[test]
    fn push_audio_streams_kast_and_updates_metrics() {
        let (eng, _) = engine_with_mock();
        let rx = UdpSocket::bind("127.0.0.1:0").expect("rx");
        rx.set_read_timeout(Some(Duration::from_secs(2))).expect("to");
        let rx_port = rx.local_addr().expect("a").port();
        eng.target.set(StationTarget::new(Ipv4Addr::LOCALHOST, 1, rx_port));

        let buf: Vec<u8> = (0..960).flat_map(|i| ((((i % 100) as f32 / 100.0) - 0.5) * 0.5).to_le_bytes()).collect();
        assert_eq!(eng.push_audio(&buf, true, 48_000, 2), 0, "не стримим до stream_start");
        eng.stream_start();
        let sent = eng.push_audio(&buf, true, 48_000, 2);
        assert_eq!(sent, 2, "480 фреймов = 2 пакета");
        let mut b = [0u8; 2048];
        for _ in 0..2 {
            let (n, _) = rx.recv_from(&mut b).expect("recv");
            assert_eq!(n, 968);
            assert!(parse_packet(&b[..n]).is_some());
        }
        let mut m = [0i64; METRICS_LEN];
        assert_eq!(eng.read_metrics(&mut m), METRICS_LEN);
        assert_eq!(m[metric::PACKETS_SENT], 2);
        assert_eq!(m[metric::FRAMES_IN], 480);
        assert!(m[metric::IN_PEAK_MICRO] > 240_000 && m[metric::IN_PEAK_MICRO] <= 250_000);
        assert_eq!(m[metric::STREAMING], 1);
        assert_eq!(m[metric::UDP_PORT], rx_port as i64);
        assert_eq!(m[metric::GAIN_MILLI], 1000);
        // пик сбрасывается после чтения
        eng.read_metrics(&mut m);
        assert_eq!(m[metric::IN_PEAK_MICRO], 0);
        // некорректный формат не паникует
        assert_eq!(eng.push_audio(&buf, true, 1, 2), -3);
        eng.stream_stop();
        eng.shutdown();
    }

    #[test]
    fn test_tone_sends_120_packets() {
        let (eng, _) = engine_with_mock();
        let rx = UdpSocket::bind("127.0.0.1:0").expect("rx");
        rx.set_read_timeout(Some(Duration::from_secs(2))).expect("to");
        eng.target.set(StationTarget::new(Ipv4Addr::LOCALHOST, 1, rx.local_addr().expect("a").port()));
        eng.play_test_tone().expect("tone");
        assert!(eng.play_test_tone().is_err(), "второй тест параллельно не запускается");
        let t0 = Instant::now();
        let mut n = 0;
        let mut b = [0u8; 2048];
        while n < 120 {
            let (len, _) = rx.recv_from(&mut b).expect("recv");
            assert_eq!(len, 968);
            n += 1;
        }
        let el = t0.elapsed();
        assert!(el > Duration::from_millis(450) && el < Duration::from_millis(1500), "реальное время: {el:?}");
        eng.shutdown();
    }

    #[test]
    fn self_healing_rescans_after_station_moves() {
        let addr = spawn_mock_katya(Arc::new(Mutex::new(Vec::new())));
        // Станция «была» на 127.0.0.9, а теперь на 127.0.0.1 (смена DHCP)
        let eng = KatyaEngine::new(EngineConfig { last_ip: "127.0.0.9".into(), http_port: addr.port(), poll_interval_ms: 500, ..Default::default() }).expect("engine");
        eng.set_network(r#"[{"ip":"127.0.0.200","prefix":24}]"#, true).expect("net");
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(20) {
            if eng.conn() == CONN_CONNECTED && eng.target().map(|t| t.ip) == Some(Ipv4Addr::LOCALHOST) {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(eng.target().map(|t| t.ip), Some(Ipv4Addr::LOCALHOST), "state: {}", eng.state_json());
        assert_eq!(eng.conn(), CONN_CONNECTED);
        eng.shutdown();
    }

    #[test]
    fn eq_dispatch_get_set_presets() {
        let mut cfg_eq = EqSettings::default();
        cfg_eq.bands[2] = 4.0;
        let eng = KatyaEngine::new(EngineConfig { eq: cfg_eq, ..Default::default() }).expect("engine");
        let v: Value = serde_json::from_str(&eng.eq_dispatch("get", "")).expect("json");
        assert_eq!(v["ok"], true);
        assert_eq!(v["data"]["settings"]["bands"][2], 4.0, "EQ из EngineConfig применён при старте");
        assert_eq!(v["data"]["curve"].as_array().map(|a| a.len()), Some(eq::DEFAULT_CURVE_POINTS));

        let v: Value = serde_json::from_str(&eng.eq_dispatch("set", r#"{"bass_db":30,"hpf_hz":60}"#)).expect("json");
        assert_eq!(v["ok"], true);
        assert_eq!(v["data"]["settings"]["bass_db"], 12.0, "санация диапазона");
        // ФВЧ 60 Гц съедает часть шельфа, поэтому пик < 12 дБ, но запас обязан его покрыть
        let peak = v["data"]["peak_db"].as_f64().unwrap_or(0.0);
        let headroom = v["data"]["headroom_db"].as_f64().unwrap_or(0.0);
        assert!(peak > 6.0, "peak {peak}");
        assert!((headroom + peak).abs() < 0.02, "headroom {headroom} vs peak {peak}");
        assert_eq!(eng.params().eq.settings().hpf_hz, 60.0);

        let before = eng.params().eq.generation();
        let v: Value = serde_json::from_str(&eng.eq_dispatch("preview", r#"{"treble_db":6}"#)).expect("json");
        assert_eq!(v["ok"], true);
        assert_eq!(eng.params().eq.generation(), before, "preview не применяет");

        let v: Value = serde_json::from_str(&eng.eq_dispatch("presets", "")).expect("json");
        assert!(v["data"].as_array().map(|a| a.len()).unwrap_or(0) >= 10);
        for bad in [("set", ""), ("set", "{oops"), ("set", r#"{"bands":[1]}"#), ("nope", "{}")] {
            let v: Value = serde_json::from_str(&eng.eq_dispatch(bad.0, bad.1)).expect("json");
            assert_eq!(v["ok"], false, "{bad:?}");
        }
        eng.shutdown();
    }

    #[test]
    fn no_network_reported() {
        let (eng, _) = engine_with_mock();
        eng.set_network("[]", false).expect("net");
        assert_eq!(eng.conn(), CONN_NO_NETWORK);
        assert!(eng.set_network("not json", false).is_err());
        eng.shutdown();
    }
}
