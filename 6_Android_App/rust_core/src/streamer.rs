//! Низколатентный UDP-передатчик KAST.
//!
//! * `socket2` + `IP_TOS = 0xB8` (DSCP EF / WMM AC_VO) — как `newPacketSender` в Go;
//! * `SO_SNDBUF = 32 КБ`, неблокирующий сокет: аудио-поток никогда не зависает на сети
//!   (переполнение = счётчик `packets_dropped`, а не заикание звука);
//! * raw fd для Android `Network.bindSocket(...)` — звук идёт через Wi-Fi даже при мобильном интернете;
//! * адрес Станции хранится в одном `AtomicU64` — горячая смена IP без блокировок и без
//!   перезапуска AudioRecord/MediaProjection.

use crate::protocol::{PacketBuilder, DEFAULT_HTTP_PORT, PACKET_BYTES};
use socket2::{Domain, Protocol, SockAddr, Socket, Type};
use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

/// DSCP EF (46) << 2 = 0xB8 -> WMM Voice priority.
pub const WMM_VOICE_TOS: u32 = 0xB8;
pub const SEND_BUFFER_BYTES: usize = 32 * 1024;

/// Адрес Станции: IP + HTTP-порт API + UDP-порт KAST.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StationTarget {
    pub ip: Ipv4Addr,
    pub http_port: u16,
    pub udp_port: u16,
}

impl StationTarget {
    pub fn new(ip: Ipv4Addr, http_port: u16, udp_port: u16) -> Self {
        Self { ip, http_port, udp_port }
    }

    #[inline]
    pub fn udp_addr(&self) -> SocketAddr {
        SocketAddr::V4(SocketAddrV4::new(self.ip, self.udp_port))
    }

    #[inline]
    pub fn http_addr(&self) -> SocketAddr {
        SocketAddr::V4(SocketAddrV4::new(self.ip, self.http_port))
    }
}

/// Атомарная ячейка цели: `ip:u32 << 32 | http:u16 << 16 | udp:u16`. `0.0.0.0` = «не выбрана».
#[derive(Debug, Default)]
pub struct Target(AtomicU64);

impl Target {
    pub fn new() -> Self {
        Self(AtomicU64::new(0))
    }

    #[inline]
    fn pack(t: StationTarget) -> u64 {
        ((u32::from(t.ip) as u64) << 32) | ((t.http_port as u64) << 16) | t.udp_port as u64
    }

    #[inline]
    fn unpack(v: u64) -> Option<StationTarget> {
        let ip = (v >> 32) as u32;
        if ip == 0 {
            return None;
        }
        Some(StationTarget { ip: Ipv4Addr::from(ip), http_port: (v >> 16) as u16, udp_port: v as u16 })
    }

    pub fn set(&self, t: StationTarget) {
        self.0.store(Self::pack(t), Ordering::Release);
    }

    #[inline]
    pub fn get(&self) -> Option<StationTarget> {
        Self::unpack(self.0.load(Ordering::Acquire))
    }

    pub fn clear(&self) {
        self.0.store(0, Ordering::Release);
    }
}

/// Метрики стрима: только атомики, UI читает их без блокировок (`Relaxed`).
#[derive(Debug, Default)]
pub struct StreamMetrics {
    pub packets_sent: AtomicU64,
    pub packets_dropped: AtomicU64,
    pub packets_gated: AtomicU64,
    pub frames_in: AtomicU64,
    pub send_errors: AtomicU64,
    pub last_errno: AtomicI32,
    pub is_silent: AtomicBool,
    in_peak: AtomicU32,
    out_peak: AtomicU32,
    gain: AtomicU32,
}

#[inline]
fn peak_bits(p: f64) -> u32 {
    // Для неотрицательных f32 порядок битов совпадает с числовым -> fetch_max работает напрямую.
    let p = if p.is_finite() { p.clamp(0.0, 16.0) } else { 0.0 };
    (p as f32).to_bits()
}

impl StreamMetrics {
    pub fn new() -> Self {
        let m = Self::default();
        m.gain.store(1.0f32.to_bits(), Ordering::Relaxed);
        m
    }

    /// Обновить пиковые уровни (максимум с момента последнего чтения UI).
    #[inline]
    pub fn note_peaks(&self, in_peak: f64, out_peak: f64) {
        self.in_peak.fetch_max(peak_bits(in_peak), Ordering::Relaxed);
        self.out_peak.fetch_max(peak_bits(out_peak), Ordering::Relaxed);
    }

    /// Прочитать и сбросить входной пик.
    pub fn take_in_peak(&self) -> f32 {
        f32::from_bits(self.in_peak.swap(0, Ordering::Relaxed))
    }

    /// Прочитать и сбросить выходной пик.
    pub fn take_out_peak(&self) -> f32 {
        f32::from_bits(self.out_peak.swap(0, Ordering::Relaxed))
    }

    #[inline]
    pub fn set_gain(&self, g: f64) {
        self.gain.store((g as f32).to_bits(), Ordering::Relaxed);
    }

    pub fn gain(&self) -> f32 {
        f32::from_bits(self.gain.load(Ordering::Relaxed))
    }

    pub fn reset_counters(&self) {
        self.packets_sent.store(0, Ordering::Relaxed);
        self.packets_dropped.store(0, Ordering::Relaxed);
        self.packets_gated.store(0, Ordering::Relaxed);
        self.frames_in.store(0, Ordering::Relaxed);
        self.send_errors.store(0, Ordering::Relaxed);
        self.last_errno.store(0, Ordering::Relaxed);
        self.is_silent.store(false, Ordering::Relaxed);
        self.in_peak.store(0, Ordering::Relaxed);
        self.out_peak.store(0, Ordering::Relaxed);
    }
}

/// UDP-передатчик KAST.
pub struct KastStreamer {
    socket: RwLock<Socket>,
    target: Arc<Target>,
    seq: AtomicU32,
    metrics: Arc<StreamMetrics>,
}

impl KastStreamer {
    pub fn new(target: Arc<Target>, metrics: Arc<StreamMetrics>) -> io::Result<Self> {
        Ok(Self { socket: RwLock::new(Self::create_socket()?), target, seq: AtomicU32::new(0), metrics })
    }

    /// Неблокирующий IPv4 UDP-сокет с WMM Voice QoS. Не связан (не `bind`/`connect`), чтобы Android
    /// мог привязать его к Wi-Fi `Network` до первой отправки.
    pub fn create_socket() -> io::Result<Socket> {
        let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        if let Err(e) = s.set_tos(WMM_VOICE_TOS) {
            log::warn!("IP_TOS=0xB8 не применён: {e}");
        }
        if let Err(e) = s.set_send_buffer_size(SEND_BUFFER_BYTES) {
            log::warn!("SO_SNDBUF не применён: {e}");
        }
        s.set_nonblocking(true)?;
        Ok(s)
    }

    fn sock(&self) -> std::sync::RwLockReadGuard<'_, Socket> {
        self.socket.read().unwrap_or_else(|p| p.into_inner())
    }

    /// raw fd сокета для `ParcelFileDescriptor.fromFd(fd)` + `Network.bindSocket(...)` (только Unix/Android).
    pub fn raw_fd(&self) -> i32 {
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            self.sock().as_raw_fd()
        }
        #[cfg(not(unix))]
        {
            -1
        }
    }

    /// Пересоздать сокет (например, после переподключения Wi-Fi старая привязка к `Network`
    /// недействительна). Возвращает новый fd. Стрим не прерывается.
    pub fn recreate_socket(&self) -> io::Result<i32> {
        let fresh = Self::create_socket()?;
        {
            let mut g = self.socket.write().unwrap_or_else(|p| p.into_inner());
            *g = fresh;
        }
        Ok(self.raw_fd())
    }

    /// Горячая смена IP/порта Станции на лету (HTTP-порт сохраняется).
    pub fn update_target(&self, ip: Ipv4Addr, udp_port: u16) {
        let http = self.target.get().map(|t| t.http_port).unwrap_or(DEFAULT_HTTP_PORT);
        self.target.set(StationTarget::new(ip, http, udp_port));
    }

    pub fn target(&self) -> Option<StationTarget> {
        self.target.get()
    }

    pub fn metrics(&self) -> &StreamMetrics {
        &self.metrics
    }

    /// Отправить готовый пакет (записывает seq). Никаких аллокаций, никаких блокировок сети.
    #[inline]
    pub fn send_packet(&self, b: &mut PacketBuilder) -> bool {
        let Some(t) = self.target.get() else {
            self.metrics.packets_dropped.fetch_add(1, Ordering::Relaxed);
            return false;
        };
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let pkt = b.finalize(seq);
        let addr = SockAddr::from(t.udp_addr());
        let res = self.sock().send_to(pkt, &addr);
        match res {
            Ok(n) if n == PACKET_BYTES => {
                self.metrics.packets_sent.fetch_add(1, Ordering::Relaxed);
                true
            }
            Ok(_) => {
                self.metrics.packets_dropped.fetch_add(1, Ordering::Relaxed);
                false
            }
            Err(e) => {
                self.metrics.packets_dropped.fetch_add(1, Ordering::Relaxed);
                if e.kind() != io::ErrorKind::WouldBlock {
                    self.metrics.send_errors.fetch_add(1, Ordering::Relaxed);
                    self.metrics.last_errno.store(e.raw_os_error().unwrap_or(-1), Ordering::Relaxed);
                }
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::parse_packet;
    use std::net::UdpSocket;
    use std::time::Duration;

    #[test]
    fn target_pack_roundtrip_and_clear() {
        let t = Target::new();
        assert!(t.get().is_none());
        let st = StationTarget::new(Ipv4Addr::new(192, 168, 31, 77), 8088, 17788);
        t.set(st);
        assert_eq!(t.get(), Some(st));
        assert_eq!(st.udp_addr().to_string(), "192.168.31.77:17788");
        assert_eq!(st.http_addr().to_string(), "192.168.31.77:8088");
        t.clear();
        assert!(t.get().is_none());
    }

    #[test]
    fn peaks_are_max_hold_until_read() {
        let m = StreamMetrics::new();
        m.note_peaks(0.2, 0.3);
        m.note_peaks(0.1, 0.9);
        m.note_peaks(f64::NAN, -1.0);
        assert!((m.take_in_peak() - 0.2).abs() < 1e-6);
        assert!((m.take_out_peak() - 0.9).abs() < 1e-6);
        assert_eq!(m.take_out_peak(), 0.0);
        assert_eq!(m.gain(), 1.0);
    }

    #[test]
    fn sends_968_byte_kast_packets_and_switches_target_hot() {
        let rx1 = UdpSocket::bind("127.0.0.1:0").expect("bind1");
        let rx2 = UdpSocket::bind("127.0.0.1:0").expect("bind2");
        rx1.set_read_timeout(Some(Duration::from_secs(2))).expect("to");
        rx2.set_read_timeout(Some(Duration::from_secs(2))).expect("to");
        let p1 = rx1.local_addr().expect("a").port();
        let p2 = rx2.local_addr().expect("a").port();

        let target = Arc::new(Target::new());
        let metrics = Arc::new(StreamMetrics::new());
        let s = KastStreamer::new(target.clone(), metrics.clone()).expect("streamer");
        let mut b = PacketBuilder::new();
        for _ in 0..240 {
            b.push_frame(100, -100);
        }
        // без цели пакет честно считается потерянным
        assert!(!s.send_packet(&mut b));
        assert_eq!(metrics.packets_dropped.load(Ordering::Relaxed), 1);

        target.set(StationTarget::new(Ipv4Addr::LOCALHOST, 8088, p1));
        assert!(s.send_packet(&mut b));
        let mut buf = [0u8; 2048];
        let (n, _) = rx1.recv_from(&mut buf).expect("recv1");
        assert_eq!(n, 968);
        let (seq0, pcm) = parse_packet(&buf[..n]).expect("kast");
        assert_eq!(&pcm[0..4], &[100, 0, 0x9C, 0xFF]);

        s.update_target(Ipv4Addr::LOCALHOST, p2);
        assert_eq!(s.target().map(|t| t.http_port), Some(8088));
        assert!(s.send_packet(&mut b));
        let (n, _) = rx2.recv_from(&mut buf).expect("recv2");
        assert_eq!(n, 968);
        let (seq1, _) = parse_packet(&buf[..n]).expect("kast");
        assert_eq!(seq1, seq0 + 1);
        assert_eq!(metrics.packets_sent.load(Ordering::Relaxed), 2);

        // смена сокета на лету не ломает поток
        let _ = s.recreate_socket().expect("recreate");
        assert!(s.send_packet(&mut b));
        let (n, _) = rx2.recv_from(&mut buf).expect("recv3");
        assert_eq!(n, 968);
    }
}
