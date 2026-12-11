//! Бинарный протокол `KAST` — 1-в-1 с `1_PC_Audio_Cast/main.go` (передатчик) и
//! `2_Katya_Assistant/src/pc_audio.go` (приёмник на Станции).
//!
//! ```text
//! offset  size  поле
//! 0       4     ASCII "KAST"
//! 4       4     u32 little-endian seq
//! 8       960   PCM: 240 стерео-фреймов S16_LE (L0 R0 L1 R1 ...) = 5 мс @ 48 кГц
//! ```
//! Итого ровно 968 байт — без IP-фрагментации на любом Wi-Fi (MTU 1500).

use crate::dsp::transparent_limit;
use std::f64::consts::PI;

pub const MAGIC: [u8; 4] = *b"KAST";
pub const DEFAULT_UDP_PORT: u16 = 17788;
pub const DEFAULT_HTTP_PORT: u16 = 8088;
pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;
pub const BYTES_PER_SAMPLE: usize = 2;
pub const FRAME_BYTES: usize = CHANNELS * BYTES_PER_SAMPLE; // 4
pub const FRAMES_PER_PACKET: usize = 240;
pub const PCM_BYTES: usize = FRAMES_PER_PACKET * FRAME_BYTES; // 960
pub const HEADER_BYTES: usize = 8;
pub const PACKET_BYTES: usize = HEADER_BYTES + PCM_BYTES; // 968
pub const PACKET_DURATION_US: u64 = 5_000;
pub const PACKETS_PER_SECOND: u32 = SAMPLE_RATE / FRAMES_PER_PACKET as u32; // 200

/// float [-1, 1] -> i16, как `int16(math.Round(x * 32767.0))` в Go (с насыщением и защитой от NaN).
#[inline]
pub fn sample_to_s16(x: f64) -> i16 {
    let v = (x * 32767.0).round();
    if v >= 32767.0 {
        32767
    } else if v <= -32768.0 {
        -32768
    } else {
        // NaN -> 0 (насыщающий cast Rust)
        v as i16
    }
}

/// i16 -> float, как `float64(int16(..)) / 32768.0` в Go.
#[inline]
pub fn s16_to_sample(v: i16) -> f64 {
    v as f64 / 32768.0
}

/// Записать заголовок `KAST` + LE seq.
#[inline]
pub fn write_header(pkt: &mut [u8; PACKET_BYTES], seq: u32) {
    pkt[0..4].copy_from_slice(&MAGIC);
    pkt[4..8].copy_from_slice(&seq.to_le_bytes());
}

/// Разобрать пакет так же, как это делает `pc_audio.go` (`n >= 12 && buf[:4] == "KAST"`).
pub fn parse_packet(pkt: &[u8]) -> Option<(u32, &[u8])> {
    if pkt.len() < 12 || pkt[0..4] != MAGIC {
        return None;
    }
    let seq = u32::from_le_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]);
    Some((seq, &pkt[HEADER_BYTES..]))
}

/// Собрать готовый пакет из 960 байт PCM.
pub fn encode_packet(seq: u32, pcm: &[u8; PCM_BYTES]) -> [u8; PACKET_BYTES] {
    let mut pkt = [0u8; PACKET_BYTES];
    write_header(&mut pkt, seq);
    pkt[HEADER_BYTES..].copy_from_slice(pcm);
    pkt
}

/// Фиксированный буфер одного пакета на стеке/в структуре: **ни одной heap-аллокации**
/// в горячем аудио-пути.
#[derive(Clone)]
pub struct PacketBuilder {
    buf: [u8; PACKET_BYTES],
    frames: usize,
}

impl Default for PacketBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl PacketBuilder {
    pub const fn new() -> Self {
        let mut buf = [0u8; PACKET_BYTES];
        buf[0] = MAGIC[0];
        buf[1] = MAGIC[1];
        buf[2] = MAGIC[2];
        buf[3] = MAGIC[3];
        Self { buf, frames: 0 }
    }

    /// Добавить стерео-фрейм. Возвращает `true`, когда пакет заполнен (240 фреймов).
    #[inline]
    pub fn push_frame(&mut self, l: i16, r: i16) -> bool {
        if self.frames >= FRAMES_PER_PACKET {
            return true;
        }
        let off = HEADER_BYTES + self.frames * FRAME_BYTES;
        let lb = l.to_le_bytes();
        let rb = r.to_le_bytes();
        self.buf[off] = lb[0];
        self.buf[off + 1] = lb[1];
        self.buf[off + 2] = rb[0];
        self.buf[off + 3] = rb[1];
        self.frames += 1;
        self.frames == FRAMES_PER_PACKET
    }

    #[inline]
    pub fn frames(&self) -> usize {
        self.frames
    }

    #[inline]
    pub fn is_full(&self) -> bool {
        self.frames >= FRAMES_PER_PACKET
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.frames == 0
    }

    /// Сбросить счётчик фреймов (заголовок `KAST` сохраняется).
    #[inline]
    pub fn reset(&mut self) {
        self.frames = 0;
    }

    /// Добить остаток пакета цифровой тишиной.
    pub fn pad_with_silence(&mut self) {
        let start = HEADER_BYTES + self.frames * FRAME_BYTES;
        for b in &mut self.buf[start..] {
            *b = 0;
        }
        self.frames = FRAMES_PER_PACKET;
    }

    /// Линейный fade-in по всему пакету (5 мс) — возобновление после паузы без щелчка.
    pub fn apply_fade_in(&mut self) {
        let n = self.frames;
        if n == 0 {
            return;
        }
        for i in 0..n {
            let k = (i + 1) as f64 / n as f64;
            let off = HEADER_BYTES + i * FRAME_BYTES;
            for c in 0..CHANNELS {
                let o = off + c * BYTES_PER_SAMPLE;
                let v = i16::from_le_bytes([self.buf[o], self.buf[o + 1]]);
                let s = ((v as f64) * k).round() as i16;
                let b = s.to_le_bytes();
                self.buf[o] = b[0];
                self.buf[o + 1] = b[1];
            }
        }
    }

    /// Прочитать фрейм (для тестов/диагности).
    pub fn frame(&self, i: usize) -> Option<(i16, i16)> {
        if i >= self.frames {
            return None;
        }
        let off = HEADER_BYTES + i * FRAME_BYTES;
        Some((
            i16::from_le_bytes([self.buf[off], self.buf[off + 1]]),
            i16::from_le_bytes([self.buf[off + 2], self.buf[off + 3]]),
        ))
    }

    /// Записать seq и вернуть готовые 968 байт для `send_to`.
    #[inline]
    pub fn finalize(&mut self, seq: u32) -> &[u8; PACKET_BYTES] {
        write_header(&mut self.buf, seq);
        &self.buf
    }

    #[inline]
    pub fn as_bytes(&self) -> &[u8; PACKET_BYTES] {
        &self.buf
    }
}

/// Длительность тестового аккорда: 0.6 с = 28 800 фреймов = ровно 120 пакетов.
pub const TEST_CHORD_FRAMES: usize = SAMPLE_RATE as usize * 6 / 10;
pub const TEST_CHORD_PACKETS: usize = TEST_CHORD_FRAMES / FRAMES_PER_PACKET;

/// Один стерео-сэмпл аккорда A-major (440 / 554.37 / 659.25 Гц) с синус-огибающей —
/// точная копия `sendTestChord` из `1_PC_Audio_Cast/main.go`.
#[inline]
pub fn test_chord_sample(i: usize) -> (f64, f64) {
    let total = TEST_CHORD_FRAMES as f64;
    let t = i as f64 / SAMPLE_RATE as f64;
    let env = (PI * i as f64 / total).sin();
    let w = 2.0 * PI;
    let l = 0.22 * env * ((w * 440.0 * t).sin() + 0.7 * (w * 554.37 * t).sin());
    let r = 0.22 * env * ((w * 554.37 * t).sin() + 0.7 * (w * 659.25 * t).sin());
    (l, r)
}

/// Потоковый генератор тестового аккорда пакетами (без аллокаций).
#[derive(Debug, Default, Clone)]
pub struct TestChord {
    pos: usize,
}

impl TestChord {
    pub fn new() -> Self {
        Self { pos: 0 }
    }

    pub fn is_done(&self) -> bool {
        self.pos >= TEST_CHORD_FRAMES
    }

    /// Заполнить очередной пакет (с гейном и прозрачным лимитером, как `pushSample` в Go).
    /// Возвращает пик пакета или `None`, если аккорд закончился.
    pub fn fill_packet(&mut self, b: &mut PacketBuilder, gain: f64) -> Option<f64> {
        if self.is_done() {
            return None;
        }
        b.reset();
        let mut peak = 0.0f64;
        while !b.is_full() && self.pos < TEST_CHORD_FRAMES {
            let (l, r) = test_chord_sample(self.pos);
            let ol = transparent_limit(l * gain);
            let or = transparent_limit(r * gain);
            peak = peak.max(ol.abs()).max(or.abs());
            b.push_frame(sample_to_s16(ol), sample_to_s16(or));
            self.pos += 1;
        }
        if !b.is_full() {
            b.pad_with_silence();
        }
        Some(peak)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Энергия на частоте `freq` (алгоритм Гёрцеля).
    fn goertzel(x: &[f64], freq: f64) -> f64 {
        let k = 2.0 * (2.0 * PI * freq / SAMPLE_RATE as f64).cos();
        let (mut s1, mut s2) = (0.0, 0.0);
        for &v in x {
            let s0 = v + k * s1 - s2;
            s2 = s1;
            s1 = s0;
        }
        (s1 * s1 + s2 * s2 - k * s1 * s2).sqrt() / x.len() as f64
    }

    #[test]
    fn packet_is_exactly_968_bytes() {
        assert_eq!(PCM_BYTES, 960);
        assert_eq!(PACKET_BYTES, 968);
        assert_eq!(FRAMES_PER_PACKET * 1_000_000 / SAMPLE_RATE as usize, 5_000);
        let mut b = PacketBuilder::new();
        for _ in 0..FRAMES_PER_PACKET {
            b.push_frame(1, -1);
        }
        assert!(b.is_full());
        assert_eq!(b.finalize(7).len(), 968);
        assert_eq!(PACKETS_PER_SECOND, 200);
    }

    #[test]
    fn header_magic_and_little_endian_seq() {
        let mut b = PacketBuilder::new();
        let pkt = b.finalize(0x0102_0304);
        assert_eq!(&pkt[0..4], b"KAST");
        assert_eq!(&pkt[4..8], &[0x04, 0x03, 0x02, 0x01]);
        let (seq, pcm) = parse_packet(pkt).expect("valid");
        assert_eq!(seq, 0x0102_0304);
        assert_eq!(pcm.len(), 960);
        assert!(parse_packet(b"KASX\0\0\0\0\0\0\0\0").is_none());
        assert!(parse_packet(b"KAST\0\0\0").is_none());
    }

    #[test]
    fn s16_le_interleaved_packing() {
        let mut b = PacketBuilder::new();
        assert!(!b.push_frame(0x1234, -2)); // -2 = 0xFFFE
        b.push_frame(i16::MAX, i16::MIN);
        let pkt = *b.as_bytes();
        assert_eq!(&pkt[8..12], &[0x34, 0x12, 0xFE, 0xFF]);
        assert_eq!(&pkt[12..16], &[0xFF, 0x7F, 0x00, 0x80]);
        assert_eq!(b.frame(0), Some((0x1234, -2)));
        assert_eq!(b.frames(), 2);
        b.pad_with_silence();
        assert!(b.is_full());
        assert!(pkt.len() == 968 && b.as_bytes()[16..].iter().all(|&x| x == 0));
    }

    #[test]
    fn sample_conversion_matches_go() {
        assert_eq!(sample_to_s16(0.0), 0);
        assert_eq!(sample_to_s16(1.0), 32767);
        assert_eq!(sample_to_s16(-1.0), -32767);
        assert_eq!(sample_to_s16(2.0), 32767);
        assert_eq!(sample_to_s16(-2.0), -32768);
        assert_eq!(sample_to_s16(f64::NAN), 0);
        assert_eq!(sample_to_s16(0.5), 16384); // round(16383.5) = 16384
        assert!((s16_to_sample(-32768) + 1.0).abs() < 1e-12);
    }

    #[test]
    fn encode_packet_roundtrip() {
        let mut pcm = [0u8; PCM_BYTES];
        for (i, b) in pcm.iter_mut().enumerate() {
            *b = i as u8;
        }
        let pkt = encode_packet(42, &pcm);
        let (seq, body) = parse_packet(&pkt).expect("valid");
        assert_eq!(seq, 42);
        assert_eq!(body, &pcm[..]);
    }

    #[test]
    fn fade_in_ramps_from_zero_to_full() {
        let mut b = PacketBuilder::new();
        for _ in 0..FRAMES_PER_PACKET {
            b.push_frame(10_000, -10_000);
        }
        b.apply_fade_in();
        let (l0, r0) = b.frame(0).expect("f0");
        let (ll, rl) = b.frame(FRAMES_PER_PACKET - 1).expect("flast");
        assert!(l0.abs() < 100 && r0.abs() < 100);
        assert_eq!((ll, rl), (10_000, -10_000));
    }

    #[test]
    fn test_chord_is_120_packets_and_correct_tones() {
        assert_eq!(TEST_CHORD_FRAMES, 28_800);
        assert_eq!(TEST_CHORD_PACKETS, 120);
        let mut chord = TestChord::new();
        let mut b = PacketBuilder::new();
        let mut packets = 0;
        let mut left = Vec::with_capacity(TEST_CHORD_FRAMES);
        let mut right = Vec::with_capacity(TEST_CHORD_FRAMES);
        let mut max_peak = 0.0f64;
        while let Some(peak) = chord.fill_packet(&mut b, 1.0) {
            assert!(b.is_full());
            assert_eq!(b.finalize(packets as u32).len(), 968);
            max_peak = max_peak.max(peak);
            for i in 0..FRAMES_PER_PACKET {
                let (l, r) = b.frame(i).expect("frame");
                left.push(s16_to_sample(l));
                right.push(s16_to_sample(r));
            }
            packets += 1;
        }
        assert_eq!(packets, 120);
        assert!(chord.is_done());
        // 0.22 * (1 + 0.7) = 0.374 — линейная зона лимитера, без искажений
        assert!(max_peak > 0.30 && max_peak < 0.375, "peak {max_peak}");
        // Синус-огибающая: начало и конец без щелчка
        assert!(left[0].abs() < 1e-3 && left[TEST_CHORD_FRAMES - 1].abs() < 1e-3);
        // L = 440 + 554.37, R = 554.37 + 659.25
        let mid = &left[9_600..19_200];
        let midr = &right[9_600..19_200];
        assert!(goertzel(mid, 440.0) > 10.0 * goertzel(mid, 659.25));
        assert!(goertzel(midr, 659.25) > 10.0 * goertzel(midr, 440.0));
        assert!(goertzel(mid, 554.37) > 0.02 && goertzel(midr, 554.37) > 0.02);
    }
}
