//! Zero-allocation конвейер: сырые байты AudioRecord (f32/i16, 1..8 каналов, 8..192 кГц)
//! -> ресемплер -> эквалайзер -> гейн/автоуровень -> прозрачный лимитер -> S16_LE -> KAST-пакеты по 5 мс
//! -> детектор тишины -> `emit(&mut PacketBuilder)`.
//!
//! Ни одной heap-аллокации на буфер: всё состояние — фиксированные поля структуры.

use crate::dsp::{
    transparent_limit, DspParams, GateDecision, LinearResampler, RmsLeveler, SilenceGate, GAIN_SMOOTHING,
    MAX_INPUT_RATE, MIN_INPUT_RATE, OUTPUT_RATE,
};
use crate::eq::Equalizer;
use crate::protocol::{sample_to_s16, PacketBuilder, FRAMES_PER_PACKET};
use std::fmt;

pub const MAX_CHANNELS: usize = 8;
/// Защита от мусора в float-потоке (некоторые прошивки отдают |x| ≫ 1).
pub const MAX_INPUT_ABS: f64 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleFormat {
    I16,
    F32,
}

impl SampleFormat {
    #[inline]
    pub const fn bytes(self) -> usize {
        match self {
            SampleFormat::I16 => 2,
            SampleFormat::F32 => 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipelineError {
    BadChannels(usize),
    BadRate(u32),
}

impl fmt::Display for PipelineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PipelineError::BadChannels(c) => write!(f, "неподдерживаемое число каналов: {c}"),
            PipelineError::BadRate(r) => write!(f, "неподдерживаемая частота: {r} Гц"),
        }
    }
}

impl std::error::Error for PipelineError {}

/// Статистика одного вызова [`AudioPipeline::push`] (на стеке).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PushStats {
    pub frames_in: u64,
    pub frames_out: u64,
    pub packets_ready: u32,
    pub packets_gated: u32,
    pub in_peak: f64,
    pub out_peak: f64,
    pub gain: f64,
    pub silent: bool,
}

struct Core {
    builder: PacketBuilder,
    eq: Equalizer,
    leveler: RmsLeveler,
    smooth_gain: f64,
    auto_prev: bool,
    pkt_peak: f64,
    gate: SilenceGate,
}

impl Core {
    fn new(gain: f64, auto: bool) -> Self {
        Self {
            builder: PacketBuilder::new(),
            eq: Equalizer::new(),
            leveler: RmsLeveler::new(gain),
            smooth_gain: gain,
            auto_prev: auto,
            pkt_peak: 0.0,
            gate: SilenceGate::new(),
        }
    }

    /// Бесшовное переключение фиксированный гейн <-> автоуровень (без скачка громкости).
    fn sync_mode(&mut self, auto: bool) {
        if auto && !self.auto_prev {
            self.leveler.reset(self.smooth_gain);
        } else if !auto && self.auto_prev {
            self.smooth_gain = self.leveler.gain();
        }
        self.auto_prev = auto;
    }

    #[inline]
    fn process_frame<F: FnMut(&mut PacketBuilder)>(
        &mut self,
        l: f64,
        r: f64,
        target_gain: f64,
        auto: bool,
        st: &mut PushStats,
        emit: &mut F,
    ) {
        let p = l.abs().max(r.abs());
        if p > self.pkt_peak {
            self.pkt_peak = p;
        }
        if p > st.in_peak {
            st.in_peak = p;
        }
        let (l, r) = self.eq.process(l, r);
        let g = if auto {
            self.leveler.process(l, r)
        } else {
            let d = target_gain - self.smooth_gain;
            if d.abs() < 1e-6 {
                self.smooth_gain = target_gain;
            } else {
                self.smooth_gain += d * GAIN_SMOOTHING;
            }
            self.smooth_gain
        };
        st.gain = g;
        let ol = transparent_limit(l * g);
        let or = transparent_limit(r * g);
        let op = ol.abs().max(or.abs());
        if op > st.out_peak {
            st.out_peak = op;
        }
        st.frames_out += 1;
        if self.builder.push_frame(sample_to_s16(ol), sample_to_s16(or)) {
            self.finish_packet(st, emit);
        }
    }

    fn finish_packet<F: FnMut(&mut PacketBuilder)>(&mut self, st: &mut PushStats, emit: &mut F) {
        match self.gate.on_packet(self.pkt_peak, FRAMES_PER_PACKET) {
            GateDecision::Drop => st.packets_gated += 1,
            GateDecision::SendResume => {
                self.builder.apply_fade_in();
                emit(&mut self.builder);
                st.packets_ready += 1;
            }
            GateDecision::Send => {
                emit(&mut self.builder);
                st.packets_ready += 1;
            }
        }
        self.builder.reset();
        self.pkt_peak = 0.0;
    }
}

/// Аудио-конвейер одного стрима.
pub struct AudioPipeline {
    resampler: LinearResampler,
    core: Core,
}

impl Default for AudioPipeline {
    fn default() -> Self {
        Self::new(1.0, false)
    }
}

impl AudioPipeline {
    pub fn new(gain: f64, auto: bool) -> Self {
        Self { resampler: LinearResampler::new(OUTPUT_RATE), core: Core::new(crate::dsp::clamp_gain(gain), auto) }
    }

    /// Полный сброс перед новым стримом.
    pub fn reset(&mut self, gain: f64, auto: bool) {
        *self = Self::new(gain, auto);
    }

    /// Тишина сейчас держит отправку на паузе?
    pub fn is_silent(&self) -> bool {
        self.core.gate.is_gated()
    }

    /// Недобранные до пакета фреймы.
    pub fn pending_frames(&self) -> usize {
        self.core.builder.frames()
    }

    /// Обработать сырой interleaved буфер. `emit` вызывается для каждого готового к отправке
    /// пакета (отправитель сам вызывает `finalize(seq)`). Хвост неполного фрейма отбрасывается.
    pub fn push<F: FnMut(&mut PacketBuilder)>(
        &mut self,
        bytes: &[u8],
        fmt: SampleFormat,
        src_rate: u32,
        src_ch: usize,
        params: &DspParams,
        mut emit: F,
    ) -> Result<PushStats, PipelineError> {
        if src_ch == 0 || src_ch > MAX_CHANNELS {
            return Err(PipelineError::BadChannels(src_ch));
        }
        if !(MIN_INPUT_RATE..=MAX_INPUT_RATE).contains(&src_rate) {
            return Err(PipelineError::BadRate(src_rate));
        }
        self.resampler.set_rate(src_rate);
        let target = params.gain();
        let auto = params.auto_gain();
        let Self { resampler, core } = self;
        core.sync_mode(auto);
        core.eq.sync(&params.eq);
        let mut st = PushStats {
            gain: if auto { core.leveler.gain() } else { core.smooth_gain },
            silent: core.gate.is_gated(),
            ..PushStats::default()
        };
        let sb = fmt.bytes();
        let fb = sb * src_ch;
        for frame in bytes.chunks_exact(fb) {
            let l = read_sample(frame, 0, fmt);
            let r = if src_ch >= 2 { read_sample(frame, sb, fmt) } else { l };
            st.frames_in += 1;
            resampler.push(l, r, &mut |a, b| core.process_frame(a, b, target, auto, &mut st, &mut emit));
        }
        st.silent = core.gate.is_gated();
        Ok(st)
    }
}

#[inline]
fn read_sample(frame: &[u8], off: usize, fmt: SampleFormat) -> f64 {
    match fmt {
        SampleFormat::I16 => match frame.get(off..off + 2) {
            Some(b) => i16::from_le_bytes([b[0], b[1]]) as f64 / 32768.0,
            None => 0.0,
        },
        SampleFormat::F32 => match frame.get(off..off + 4) {
            Some(b) => {
                let v = f32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64;
                if v.is_finite() {
                    v.clamp(-MAX_INPUT_ABS, MAX_INPUT_ABS)
                } else {
                    0.0
                }
            }
            None => 0.0,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{parse_packet, PACKET_BYTES};
    use std::f64::consts::PI;

    fn i16_bytes(samples: &[i16]) -> Vec<u8> {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    fn f32_bytes(samples: &[f32]) -> Vec<u8> {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    fn collect(p: &mut AudioPipeline, bytes: &[u8], fmt: SampleFormat, rate: u32, ch: usize, params: &DspParams) -> (Vec<[u8; PACKET_BYTES]>, PushStats) {
        let mut out = Vec::new();
        let mut seq = 0u32;
        let st = p
            .push(bytes, fmt, rate, ch, params, |b| {
                out.push(*b.finalize(seq));
                seq += 1;
            })
            .expect("push");
        (out, st)
    }

    #[test]
    fn stereo_i16_48k_passthrough_is_linear() {
        let params = DspParams::new(1.0, false);
        let mut p = AudioPipeline::new(1.0, false);
        let mut s = Vec::new();
        for i in 0..480 {
            s.push(((i * 37) % 8000) as i16 - 4000);
            s.push(-(((i * 11) % 6000) as i16) + 3000);
        }
        let (pk, st) = collect(&mut p, &i16_bytes(&s), SampleFormat::I16, 48_000, 2, &params);
        assert_eq!(pk.len(), 2);
        assert_eq!(st.frames_in, 480);
        assert_eq!(st.packets_ready, 2);
        for (n, pkt) in pk.iter().enumerate() {
            let (seq, pcm) = parse_packet(pkt).expect("kast");
            assert_eq!(seq, n as u32);
            for f in 0..240 {
                let l = i16::from_le_bytes([pcm[f * 4], pcm[f * 4 + 1]]);
                let r = i16::from_le_bytes([pcm[f * 4 + 2], pcm[f * 4 + 3]]);
                let idx = (n * 240 + f) * 2;
                // |v| < 16384 -> v*32767/32768 округляется обратно в v бит-в-бит
                assert_eq!(l, s[idx]);
                assert_eq!(r, s[idx + 1]);
            }
        }
    }

    #[test]
    fn mono_is_duplicated_to_both_channels() {
        let params = DspParams::default();
        let mut p = AudioPipeline::default();
        let s: Vec<i16> = (0..240).map(|i| (i * 10) as i16).collect();
        let (pk, _) = collect(&mut p, &i16_bytes(&s), SampleFormat::I16, 48_000, 1, &params);
        assert_eq!(pk.len(), 1);
        let (_, pcm) = parse_packet(&pk[0]).expect("kast");
        for f in 0..240 {
            let l = i16::from_le_bytes([pcm[f * 4], pcm[f * 4 + 1]]);
            let r = i16::from_le_bytes([pcm[f * 4 + 2], pcm[f * 4 + 3]]);
            assert_eq!(l, r);
            assert_eq!(l, s[f]);
        }
    }

    #[test]
    fn float_input_with_gain_and_limiter_never_clips() {
        let params = DspParams::new(3.0, false);
        let mut p = AudioPipeline::new(3.0, false);
        let s: Vec<f32> = (0..4800).map(|i| (0.9 * (2.0 * PI * 1000.0 * i as f64 / 48_000.0).sin()) as f32).flat_map(|v| [v, -v]).collect();
        let (pk, st) = collect(&mut p, &f32_bytes(&s), SampleFormat::F32, 48_000, 2, &params);
        assert_eq!(pk.len(), 20);
        assert!(st.out_peak < 1.0 && st.out_peak > 0.96);
        assert!((st.in_peak - 0.9).abs() < 1e-3);
        for pkt in &pk {
            let (_, pcm) = parse_packet(pkt).expect("kast");
            for c in pcm.chunks_exact(2) {
                let v = i16::from_le_bytes([c[0], c[1]]);
                assert!(v > -32767 && v < 32767);
            }
        }
        // NaN/inf во входе не ломают поток
        let bad = f32_bytes(&[f32::NAN, f32::INFINITY].repeat(240));
        let (pk2, _) = collect(&mut p, &bad, SampleFormat::F32, 48_000, 2, &params);
        assert_eq!(pk2.len(), 1);
    }

    #[test]
    fn resampled_44100_input_produces_200_packets_per_second() {
        let params = DspParams::default();
        let mut p = AudioPipeline::default();
        let mut total = 0usize;
        let chunk: Vec<f32> = (0..441).map(|i| (0.3 * (2.0 * PI * 440.0 * i as f64 / 44_100.0).sin()) as f32).flat_map(|v| [v, v]).collect();
        let bytes = f32_bytes(&chunk);
        for _ in 0..100 {
            let (pk, _) = collect(&mut p, &bytes, SampleFormat::F32, 44_100, 2, &params);
            total += pk.len();
        }
        // 1 секунда входа -> 48 000 фреймов -> 200 пакетов (±1 из-за фазы)
        assert!((total as i64 - 200).abs() <= 1, "{total}");
    }

    #[test]
    fn silence_longer_than_one_second_pauses_and_resumes_with_fade() {
        let params = DspParams::default();
        let mut p = AudioPipeline::default();
        let zeros = vec![0u8; 480 * 4]; // 10 мс stereo i16
        let mut sent = 0;
        let mut gated = 0;
        for _ in 0..150 {
            // 1.5 с тишины
            let (pk, st) = collect(&mut p, &zeros, SampleFormat::I16, 48_000, 2, &params);
            sent += pk.len();
            gated += st.packets_gated as usize;
        }
        assert_eq!(sent, 200, "ровно 1.0 с тишины ещё уходит на Станцию");
        assert_eq!(gated, 100);
        assert!(p.is_silent());
        // звук вернулся -> первый же пакет уходит, с плавным фейдом
        let loud = i16_bytes(&[12_000i16; 480]);
        let (pk, st) = collect(&mut p, &loud, SampleFormat::I16, 48_000, 2, &params);
        assert_eq!(pk.len(), 1);
        assert!(!st.silent);
        let (_, pcm) = parse_packet(&pk[0]).expect("kast");
        let first = i16::from_le_bytes([pcm[0], pcm[1]]);
        let last = i16::from_le_bytes([pcm[956], pcm[957]]);
        assert!(first.abs() < 200, "fade-in start {first}");
        assert!((last as i32 - 11_999).abs() <= 2, "fade-in end {last}");
    }

    #[test]
    fn gain_change_on_the_fly_is_smooth() {
        let params = DspParams::new(1.0, false);
        let mut p = AudioPipeline::new(1.0, false);
        let dc = i16_bytes(&[8_000i16; 2 * 2400]);
        collect(&mut p, &dc, SampleFormat::I16, 48_000, 2, &params);
        params.set_gain(2.0);
        let (pk, st) = collect(&mut p, &dc, SampleFormat::I16, 48_000, 2, &params);
        let mut prev = 8_000i32;
        for pkt in &pk {
            let (_, pcm) = parse_packet(pkt).expect("kast");
            for f in pcm.chunks_exact(4) {
                let v = i16::from_le_bytes([f[0], f[1]]) as i32;
                assert!((v - prev).abs() <= 40, "jump {prev} -> {v}");
                prev = v;
            }
        }
        assert!(st.gain > 1.9 && st.gain <= 2.0);
    }

    #[test]
    fn auto_gain_toggle_has_no_jump() {
        let params = DspParams::new(1.5, false);
        let mut p = AudioPipeline::new(1.5, false);
        let s = i16_bytes(&[3_000i16; 2 * 960]);
        let (_, st1) = collect(&mut p, &s, SampleFormat::I16, 48_000, 2, &params);
        params.set_auto_gain(true);
        let (_, st2) = collect(&mut p, &s, SampleFormat::I16, 48_000, 2, &params);
        assert!((st1.gain - 1.5).abs() < 1e-9);
        assert!((st2.gain - 1.5).abs() < 1e-9, "автоуровень стартует с текущего гейна");
    }

    #[test]
    fn rejects_bad_formats() {
        let params = DspParams::default();
        let mut p = AudioPipeline::default();
        assert_eq!(p.push(&[0u8; 8], SampleFormat::I16, 48_000, 0, &params, |_| {}), Err(PipelineError::BadChannels(0)));
        assert_eq!(p.push(&[0u8; 8], SampleFormat::I16, 1_000, 2, &params, |_| {}), Err(PipelineError::BadRate(1_000)));
        // хвост неполного фрейма отбрасывается, никаких паник
        let st = p.push(&[1u8; 7], SampleFormat::I16, 48_000, 2, &params, |_| {}).expect("ok");
        assert_eq!(st.frames_in, 1);
        // 6 каналов (5.1) -> берём L/R
        let st = p.push(&[0u8; 12 * 10], SampleFormat::I16, 48_000, 6, &params, |_| {}).expect("ok");
        assert_eq!(st.frames_in, 10);
    }

    #[test]
    fn equalizer_runs_inside_pipeline_and_changes_live() {
        use crate::eq::EqSettings;
        let params = DspParams::default();
        let mut p = AudioPipeline::default();
        // 1 кГц, амплитуда 0.1, 0.5 с stereo f32
        let tone: Vec<f32> = (0..24_000).map(|i| (0.1 * (2.0 * PI * 1000.0 * i as f64 / 48_000.0).sin()) as f32).flat_map(|v| [v, v]).collect();
        let bytes = f32_bytes(&tone);
        let peak_of = |pk: &[[u8; PACKET_BYTES]]| -> f64 {
            let mut m = 0i32;
            for pkt in pk.iter().skip(20) {
                let (_, pcm) = parse_packet(pkt).expect("kast");
                for c in pcm.chunks_exact(2) {
                    m = m.max((i16::from_le_bytes([c[0], c[1]]) as i32).abs());
                }
            }
            m as f64 / 32767.0
        };
        let (pk, _) = collect(&mut p, &bytes, SampleFormat::F32, 48_000, 2, &params);
        let flat = peak_of(&pk);
        assert!((flat - 0.1).abs() < 0.002, "плоский EQ не меняет уровень: {flat}");
        // +6 дБ на 1 кГц без авто-запаса -> вдвое громче, применяется на лету без перезапуска
        let mut s = EqSettings { auto_headroom: false, ..EqSettings::default() };
        s.bands[5] = 6.0;
        params.eq.set(s);
        let (pk, _) = collect(&mut p, &bytes, SampleFormat::F32, 48_000, 2, &params);
        let boosted = peak_of(&pk);
        assert!((boosted / flat - 1.995).abs() < 0.05, "буст: {boosted}");
        // авто-запас возвращает уровень пика к исходному
        params.eq.set(EqSettings { auto_headroom: true, ..s });
        let (pk, _) = collect(&mut p, &bytes, SampleFormat::F32, 48_000, 2, &params);
        let safe = peak_of(&pk);
        assert!((safe - flat).abs() < 0.004, "авто-запас: {safe}");
    }
}
