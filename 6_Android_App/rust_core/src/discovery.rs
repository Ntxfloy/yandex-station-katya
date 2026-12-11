//! Многоуровневый автопоиск Станции в любой локальной сети (без хардкода `192.168.0.*`).
//!
//! 1. **Кэш**: `GET http://<last_ip>:8088/api/status` с таймаутом ~600 мс.
//! 2. **Подсети**: Android передаёт `(local_ipv4, prefix_len)` Wi-Fi (и других LAN-интерфейсов,
//!    например точки доступа). Приоритет: последний IP и его соседи -> `.1..50` -> остальной `/24`
//!    -> соседние `/24`-блоки для широких масок (`/16`, `/8`), с ограничением `max_hosts`.
//! 3. **Турбо-скан**: пул 48–64 потоков (`std::thread::scope`, стек 128 КБ), `connect_timeout` ~300 мс,
//!    на том же TCP-соединении сразу `GET /api/status` и проверка `"Katya"` в `version`.
//!    Первая находка взводит `AtomicBool` и останавливает все потоки. `/24` — за 1–2 с.
//!
//! `/proc/net/arp` не используется (на Android 10+ закрыт SELinux).

use crate::api::StationStatus;
use crate::http::{self, HttpError};
use crate::protocol::{DEFAULT_HTTP_PORT, DEFAULT_UDP_PORT};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fmt;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscoveryConfig {
    pub http_port: u16,
    pub udp_port: u16,
    pub cache_timeout_ms: u64,
    pub connect_timeout_ms: u64,
    pub http_timeout_ms: u64,
    pub workers: usize,
    pub max_hosts: usize,
}

impl Default for DiscoveryConfig {
    fn default() -> Self {
        Self {
            http_port: DEFAULT_HTTP_PORT,
            udp_port: DEFAULT_UDP_PORT,
            cache_timeout_ms: 600,
            connect_timeout_ms: 300,
            http_timeout_ms: 900,
            workers: 56,
            max_hosts: 4096,
        }
    }
}

/// Входные данные поиска.
#[derive(Debug, Clone, Default)]
pub struct DiscoveryInput {
    pub last_known: Option<Ipv4Addr>,
    /// `(локальный IPv4, длина префикса)` — Wi-Fi первым.
    pub interfaces: Vec<(Ipv4Addr, u8)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FoundStation {
    pub ip: String,
    pub http_port: u16,
    pub udp_port: u16,
    pub status: StationStatus,
    pub elapsed_ms: u64,
    pub probed_hosts: usize,
    pub from_cache: bool,
}

#[derive(Debug)]
pub enum DiscoveryError {
    NoNetwork,
    NotFound { probed: usize, elapsed_ms: u64 },
    Cancelled,
}

impl fmt::Display for DiscoveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DiscoveryError::NoNetwork => write!(f, "Нет локальной сети для поиска — подключитесь к Wi-Fi Станции"),
            DiscoveryError::NotFound { probed, elapsed_ms } => write!(
                f,
                "Станция не найдена (проверено {probed} адресов за {:.1} с). Проверьте, что телефон в той же Wi-Fi сети и Катя запущена",
                *elapsed_ms as f64 / 1000.0
            ),
            DiscoveryError::Cancelled => write!(f, "Поиск отменён"),
        }
    }
}

impl std::error::Error for DiscoveryError {}

#[derive(Debug)]
pub enum ProbeError {
    Http(HttpError),
    NotKatya,
}

impl fmt::Display for ProbeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProbeError::Http(e) => write!(f, "{e}"),
            ProbeError::NotKatya => write!(f, "на порту отвечает не Катя"),
        }
    }
}

impl std::error::Error for ProbeError {}

/// RFC 1918: `10/8`, `172.16/12`, `192.168/16`.
pub fn is_private_ipv4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 10 || (o[0] == 172 && (16..=31).contains(&o[1])) || (o[0] == 192 && o[1] == 168)
}

/// Распознать ответ `/api/status` Кати. Чужие серверы (роутеры, NAS, камеры на 8088) отсеиваются.
/// Парсинг двухступенчатый: сначала `version` из произвольного JSON, затем типизированный
/// разбор — если в будущей версии Кати поменяются типы полей, Станция всё равно найдётся.
pub fn parse_katya_status(body: &[u8]) -> Option<StationStatus> {
    let v: serde_json::Value = serde_json::from_slice(body).ok()?;
    let version = v.get("version")?.as_str()?.to_string();
    if !version.contains("Katya") {
        return None;
    }
    match serde_json::from_value::<StationStatus>(v) {
        Ok(s) => Some(s),
        Err(_) => Some(StationStatus { version, ..StationStatus::default() }),
    }
}

/// Одна проба: TCP connect -> `GET /api/status` на том же соединении -> проверка `Katya`.
pub fn probe_station(ip: Ipv4Addr, port: u16, connect_timeout: Duration, http_timeout: Duration) -> Result<StationStatus, ProbeError> {
    let addr = SocketAddr::V4(SocketAddrV4::new(ip, port));
    let stream = TcpStream::connect_timeout(&addr, connect_timeout).map_err(|e| ProbeError::Http(HttpError::Connect(e)))?;
    let resp = http::request_on_stream(stream, &addr.to_string(), "GET", "/api/status", None, http_timeout).map_err(ProbeError::Http)?;
    if resp.status != 200 {
        return Err(ProbeError::NotKatya);
    }
    parse_katya_status(&resp.body).ok_or(ProbeError::NotKatya)
}

struct HostList {
    out: Vec<Ipv4Addr>,
    seen: HashSet<u32>,
    max: usize,
    net: u32,
    bcast: u32,
    local: u32,
}

impl HostList {
    fn full(&self) -> bool {
        self.out.len() >= self.max
    }

    fn in_subnet(&self, u: u32) -> bool {
        u > self.net && u < self.bcast
    }

    fn add(&mut self, u: u32) {
        if self.full() || u == self.local || !self.in_subnet(u) {
            return;
        }
        let last = (u & 0xFF) as u8;
        if last == 0 || last == 255 {
            return;
        }
        if self.seen.insert(u) {
            self.out.push(Ipv4Addr::from(u));
        }
    }

    /// Добавить `/24`-блок: сначала `.1..50` (типичный DHCP-пул домашних роутеров), затем остальное.
    fn add_block(&mut self, base: u32) {
        for h in 1..=50u32 {
            self.add(base | h);
        }
        for h in 51..=254u32 {
            self.add(base | h);
        }
    }
}

/// Список хостов подсети в порядке приоритета (без себя, сети и широковещательного адреса).
/// `prefix` 0 или > 30 (например, `/32` на некоторых прошивках) трактуется как `/24`.
pub fn subnet_hosts(local: Ipv4Addr, prefix: u8, last_known: Option<Ipv4Addr>, max_hosts: usize) -> Vec<Ipv4Addr> {
    let prefix = if prefix == 0 || prefix > 30 { 24 } else { prefix };
    let local_u = u32::from(local);
    let mask: u32 = u32::MAX << (32 - prefix as u32);
    let net = local_u & mask;
    let bcast = net | !mask;
    let mut hl = HostList { out: Vec::with_capacity(max_hosts.min(1024)), seen: HashSet::new(), max: max_hosts, net, bcast, local: local_u };

    let own_block = local_u & 0xFFFF_FF00;
    let last = last_known.map(u32::from).filter(|u| hl.in_subnet(*u));

    // 1. последний рабочий IP и его ближайшие соседи (DHCP часто выдаёт «соседний» адрес)
    if let Some(u) = last {
        hl.add(u);
        let block = u & 0xFFFF_FF00;
        for d in 1..=8u32 {
            let up = u.wrapping_add(d);
            if up & 0xFFFF_FF00 == block {
                hl.add(up);
            }
            let down = u.wrapping_sub(d);
            if down & 0xFFFF_FF00 == block {
                hl.add(down);
            }
        }
        // для широких сетей: блок последнего IP может отличаться от своего
        if block != own_block {
            hl.add_block(own_block);
            hl.add_block(block);
        }
    }
    // 2. свой /24
    hl.add_block(own_block);
    // 3. соседние /24 блоки (только для масок шире /24)
    if prefix < 24 {
        let mut d: u32 = 1;
        loop {
            if hl.full() {
                break;
            }
            let up = own_block.checked_add(d << 8).filter(|b| *b <= bcast && *b > net.saturating_sub(1));
            let down = own_block.checked_sub(d << 8).filter(|b| *b >= net);
            if up.is_none() && down.is_none() {
                break;
            }
            if let Some(b) = up {
                hl.add_block(b);
            }
            if let Some(b) = down {
                hl.add_block(b);
            }
            d += 1;
            if d > 0xFFFF {
                break;
            }
        }
    }
    hl.out
}

/// Параллельный скан списка хостов. Возвращает первую найденную Станцию и число проб.
pub fn scan_hosts(hosts: &[Ipv4Addr], cfg: &DiscoveryConfig, cancel: &AtomicBool) -> (Option<(Ipv4Addr, StationStatus)>, usize) {
    if hosts.is_empty() {
        return (None, 0);
    }
    let next = AtomicUsize::new(0);
    let probed = AtomicUsize::new(0);
    let found = AtomicBool::new(false);
    let result: Mutex<Option<(Ipv4Addr, StationStatus)>> = Mutex::new(None);
    let connect_to = Duration::from_millis(cfg.connect_timeout_ms.max(50));
    let http_to = Duration::from_millis(cfg.http_timeout_ms.max(100));
    let port = cfg.http_port;

    let worker = || loop {
        if found.load(Ordering::Acquire) || cancel.load(Ordering::Relaxed) {
            break;
        }
        let idx = next.fetch_add(1, Ordering::Relaxed);
        let Some(&ip) = hosts.get(idx) else { break };
        probed.fetch_add(1, Ordering::Relaxed);
        if let Ok(st) = probe_station(ip, port, connect_to, http_to) {
            if !found.swap(true, Ordering::AcqRel) {
                *result.lock().unwrap_or_else(|p| p.into_inner()) = Some((ip, st));
            }
            break;
        }
    };

    let workers = cfg.workers.clamp(1, 128).min(hosts.len());
    thread::scope(|s| {
        let mut spawned = 0usize;
        for i in 0..workers {
            let r = thread::Builder::new().name(format!("katya-scan-{i}")).stack_size(128 * 1024).spawn_scoped(s, worker);
            match r {
                Ok(_) => spawned += 1,
                Err(e) => {
                    log::warn!("не удалось создать поток скана #{i}: {e}");
                    break;
                }
            }
        }
        if spawned == 0 {
            worker();
        }
    });

    let res = result.into_inner().unwrap_or_else(|p| p.into_inner());
    (res, probed.load(Ordering::Relaxed))
}

/// Полный многоуровневый поиск.
pub fn discover(input: &DiscoveryInput, cfg: &DiscoveryConfig, cancel: &AtomicBool) -> Result<FoundStation, DiscoveryError> {
    let started = Instant::now();
    let make = |ip: Ipv4Addr, st: StationStatus, probed: usize, from_cache: bool| {
        let udp = if st.pc_audio.port > 0 && st.pc_audio.port <= u16::MAX as i64 { st.pc_audio.port as u16 } else { cfg.udp_port };
        FoundStation {
            ip: ip.to_string(),
            http_port: cfg.http_port,
            udp_port: udp,
            status: st,
            elapsed_ms: started.elapsed().as_millis() as u64,
            probed_hosts: probed,
            from_cache,
        }
    };

    // Шаг 1: мгновенный кэш
    if let Some(ip) = input.last_known {
        let t = Duration::from_millis(cfg.cache_timeout_ms.max(100));
        if let Ok(st) = probe_station(ip, cfg.http_port, t, t) {
            log::info!("Станция на прежнем IP {ip}");
            return Ok(make(ip, st, 1, true));
        }
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(DiscoveryError::Cancelled);
    }

    // Шаг 2: адреса подсетей в порядке приоритета
    let mut hosts: Vec<Ipv4Addr> = Vec::new();
    let mut seen: HashSet<Ipv4Addr> = HashSet::new();
    for &(ip, prefix) in &input.interfaces {
        // (loopback допускается специально: на нём работают интеграционные тесты; Android его не передаёт)
        if ip.is_unspecified() || ip.is_broadcast() {
            continue;
        }
        // неприватные сети (CGNAT, link-local) сканируем только в пределах своего /24
        let p = if is_private_ipv4(ip) { prefix } else { prefix.max(24) };
        let budget = cfg.max_hosts.saturating_sub(hosts.len());
        if budget == 0 {
            break;
        }
        for h in subnet_hosts(ip, p, input.last_known, budget) {
            if seen.insert(h) {
                hosts.push(h);
            }
        }
    }
    if hosts.is_empty() {
        return Err(DiscoveryError::NoNetwork);
    }

    // Шаг 3: турбо-скан
    log::info!("Турбо-скан {} адресов, {} потоков", hosts.len(), cfg.workers);
    let (res, probed) = scan_hosts(&hosts, cfg, cancel);
    match res {
        Some((ip, st)) => {
            log::info!("Станция найдена: {ip} ({} мс, {probed} проб)", started.elapsed().as_millis());
            Ok(make(ip, st, probed + usize::from(input.last_known.is_some()), false))
        }
        None if cancel.load(Ordering::Relaxed) => Err(DiscoveryError::Cancelled),
        None => Err(DiscoveryError::NotFound { probed, elapsed_ms: started.elapsed().as_millis() as u64 }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::tests::{spawn_mock_katya, STATUS_JSON};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;

    fn ip(s: &str) -> Ipv4Addr {
        s.parse().expect("ip")
    }

    #[test]
    fn private_ranges() {
        assert!(is_private_ipv4(ip("192.168.43.1")));
        assert!(is_private_ipv4(ip("10.20.30.40")));
        assert!(is_private_ipv4(ip("172.16.0.1")));
        assert!(is_private_ipv4(ip("172.31.255.1")));
        assert!(!is_private_ipv4(ip("172.32.0.1")));
        assert!(!is_private_ipv4(ip("100.64.1.1")));
        assert!(!is_private_ipv4(ip("8.8.8.8")));
    }

    #[test]
    fn slash24_hosts_priority_and_bounds() {
        let h = subnet_hosts(ip("192.168.1.23"), 24, None, 4096);
        assert_eq!(h.len(), 253, "254 хоста минус себя");
        assert_eq!(h[0], ip("192.168.1.1"));
        assert_eq!(h[49 - 1], ip("192.168.1.50"), "пропущен .23 — это мы");
        assert!(!h.contains(&ip("192.168.1.23")));
        assert!(!h.contains(&ip("192.168.1.0")));
        assert!(!h.contains(&ip("192.168.1.255")));
        assert!(h.iter().all(|a| a.octets()[..3] == [192, 168, 1]));
        let uniq: HashSet<_> = h.iter().collect();
        assert_eq!(uniq.len(), h.len());
    }

    #[test]
    fn last_known_ip_and_neighbours_go_first() {
        let h = subnet_hosts(ip("192.168.0.10"), 24, Some(ip("192.168.0.77")), 4096);
        assert_eq!(h[0], ip("192.168.0.77"));
        assert_eq!(&h[1..5], &[ip("192.168.0.78"), ip("192.168.0.76"), ip("192.168.0.79"), ip("192.168.0.75")]);
        assert_eq!(h[17], ip("192.168.0.1"));
        assert_eq!(h.len(), 253);
        // чужой «последний IP» из другой сети игнорируется
        let h2 = subnet_hosts(ip("10.0.5.2"), 24, Some(ip("192.168.0.4")), 4096);
        assert_eq!(h2[0], ip("10.0.5.1"));
    }

    #[test]
    fn slash16_own_block_then_neighbours_with_cap() {
        let h = subnet_hosts(ip("172.20.5.10"), 16, None, 1000);
        assert_eq!(h.len(), 1000);
        assert!(h[..253].iter().all(|a| a.octets()[2] == 5));
        assert_eq!(h[253], ip("172.20.6.1"));
        assert_eq!(h[253 + 254], ip("172.20.4.1"));
        assert!(h.iter().all(|a| a.octets()[..2] == [172, 20]));
        // край сети: блок .0.x — вниз идти некуда
        let e = subnet_hosts(ip("192.168.0.5"), 16, None, 600);
        assert_eq!(e.len(), 600);
        assert!(e.iter().all(|a| a.octets()[..2] == [192, 168]));
        assert_eq!(e[253], ip("192.168.1.1"));
        // /16 целиком: 256*254 - 1(себя) хостов без дублей
        let all = subnet_hosts(ip("192.168.7.7"), 16, None, 1_000_000);
        assert_eq!(all.len(), 256 * 254 - 1);
    }

    #[test]
    fn small_and_odd_prefixes() {
        let h = subnet_hosts(ip("192.168.1.130"), 25, None, 4096);
        assert_eq!(h.len(), 125); // .129..=.254 без себя
        assert!(h.iter().all(|a| a.octets()[3] >= 129));
        let h32 = subnet_hosts(ip("192.168.1.130"), 32, None, 4096);
        assert_eq!(h32.len(), 253, "/32 трактуем как /24");
        let wide = subnet_hosts(ip("10.1.2.3"), 8, Some(ip("10.9.9.9")), 2000);
        assert_eq!(wide[0], ip("10.9.9.9"));
        assert_eq!(wide.len(), 2000);
    }

    #[test]
    fn recognises_katya_and_rejects_foreign_servers() {
        assert!(parse_katya_status(STATUS_JSON.as_bytes()).is_some());
        assert!(parse_katya_status(br#"{"version":"Katya v9","volume":"loud"}"#).map(|s| s.version) == Some("Katya v9".into()));
        assert!(parse_katya_status(br#"{"version":"nginx 1.25"}"#).is_none());
        assert!(parse_katya_status(br#"{"status":"ok"}"#).is_none());
        assert!(parse_katya_status(b"<html>router login</html>").is_none());
        assert!(parse_katya_status(br#"["Katya"]"#).is_none());
        assert!(parse_katya_status(br#"{"version":42}"#).is_none());
    }

    fn spawn_foreign_server() -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = l.local_addr().expect("a").port();
        thread::spawn(move || {
            for c in l.incoming() {
                let Ok(mut s) = c else { continue };
                let mut b = [0u8; 1024];
                let _ = s.read(&mut b);
                let body = r#"{"version":"Synology DSM"}"#;
                let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes());
            }
        });
        port
    }

    #[test]
    fn probe_distinguishes_katya_from_foreign_http() {
        let addr = spawn_mock_katya(Arc::new(Mutex::new(Vec::new())));
        let t = Duration::from_millis(800);
        let st = probe_station(Ipv4Addr::LOCALHOST, addr.port(), t, t).expect("katya");
        assert_eq!(st.version, "Katya v5.3");
        let foreign = spawn_foreign_server();
        assert!(matches!(probe_station(Ipv4Addr::LOCALHOST, foreign, t, t), Err(ProbeError::NotKatya)));
    }

    #[test]
    fn parallel_scan_finds_station_and_stops_early() {
        let addr = spawn_mock_katya(Arc::new(Mutex::new(Vec::new())));
        let cfg = DiscoveryConfig { http_port: addr.port(), workers: 8, connect_timeout_ms: 200, http_timeout_ms: 800, ..Default::default() };
        // на 127.0.0.2..9 никто не слушает -> мгновенный RST/отказ; Станция на 127.0.0.1
        let mut hosts: Vec<Ipv4Addr> = (2..10).map(|i| Ipv4Addr::new(127, 0, 0, i)).collect();
        hosts.push(Ipv4Addr::LOCALHOST);
        hosts.extend((10..200).map(|i| Ipv4Addr::new(127, 0, 0, i)));
        let cancel = AtomicBool::new(false);
        let t0 = Instant::now();
        let (res, probed) = scan_hosts(&hosts, &cfg, &cancel);
        let (found_ip, st) = res.expect("found");
        assert_eq!(found_ip, Ipv4Addr::LOCALHOST);
        assert!(st.is_katya());
        assert!(probed < hosts.len(), "остановились рано: {probed}");
        assert!(t0.elapsed() < Duration::from_secs(5));

        // отмена
        cancel.store(true, Ordering::Relaxed);
        let (res, _) = scan_hosts(&hosts, &cfg, &cancel);
        assert!(res.is_none());
    }

    #[test]
    fn discover_uses_cache_first() {
        let addr = spawn_mock_katya(Arc::new(Mutex::new(Vec::new())));
        let cfg = DiscoveryConfig { http_port: addr.port(), ..Default::default() };
        let input = DiscoveryInput { last_known: Some(Ipv4Addr::LOCALHOST), interfaces: vec![] };
        let f = discover(&input, &cfg, &AtomicBool::new(false)).expect("found");
        assert!(f.from_cache);
        assert_eq!(f.ip, "127.0.0.1");
        assert_eq!(f.udp_port, 17788, "UDP-порт берётся из pc_audio.port");
        // без кэша и интерфейсов — честная ошибка
        let none = discover(&DiscoveryInput::default(), &cfg, &AtomicBool::new(false));
        assert!(matches!(none, Err(DiscoveryError::NoNetwork)));
    }
}
