//! AutoEq (github.com/jaakkopasanen/AutoEq): индекс тысяч наушников, поиск и парсинг профилей.
//!
//! * `results/INDEX.md`: строки `- [Name](./source/rig/Name%20Enc) by source on rig`.
//! * `<path>/<Name> GraphicEQ.txt`: `GraphicEQ: 20 -0.2; 21 -0.2; ...` — точная кривая коррекции.
//! * `ParametricEQ.txt` (и экспорт autoeq.app): `Preamp: -6.3 dB` + `Filter 1: ON PK Fc 105 Hz Gain 6.5 dB Q 0.70`.
//!
//! Сеть не здесь: Kotlin скачивает текст по HTTPS (системный TLS), Rust его разбирает.

use crate::curve::{high_shelf_db, log_grid, low_shelf_db, peaking_db};
use serde::Serialize;

pub const RESULTS_BASE: &str = "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/results/";
pub const INDEX_URL: &str = "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/results/INDEX.md";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IndexEntry {
    pub name: String,
    /// Путь относительно `results/`, уже URL-кодированный.
    pub path: String,
    pub source: String,
    pub rig: String,
}

impl IndexEntry {
    pub fn graphic_eq_url(&self) -> String {
        let last = self.path.rsplit('/').next().unwrap_or("");
        format!("{RESULTS_BASE}{}/{last}%20GraphicEQ.txt", self.path)
    }

    /// Человеческая подпись источника измерения.
    pub fn label(&self) -> String {
        if self.rig.is_empty() {
            self.source.clone()
        } else {
            format!("{} · {}", self.source, self.rig)
        }
    }
}

/// Разобрать `INDEX.md`. Нераспознанные строки пропускаются.
pub fn parse_index(text: &str) -> Vec<IndexEntry> {
    text.lines().filter_map(parse_index_line).collect()
}

fn parse_index_line(line: &str) -> Option<IndexEntry> {
    let rest = line.trim().strip_prefix("- [")?;
    let close = rest.find("](")?;
    let name = rest[..close].trim();
    let after = &rest[close + 2..];
    // в пути бывают скобки: "(ANC%20Off))" -> ищем именно ") by ", иначе последнюю ")"
    let (path, tail) = match after.find(") by ") {
        Some(i) => (&after[..i], &after[i + 5..]),
        None => (&after[..after.rfind(')')?], ""),
    };
    let path = path.trim().trim_start_matches("./").trim_matches('/');
    if name.is_empty() || path.is_empty() || path.contains(' ') {
        return None;
    }
    let tail = tail.trim();
    let (source, rig) = match tail.find(" on ") {
        Some(i) => (tail[..i].trim(), tail[i + 4..].trim()),
        None => (tail, ""),
    };
    Some(IndexEntry { name: name.to_string(), path: path.to_string(), source: source.to_string(), rig: rig.to_string() })
}

fn source_rank(source: &str) -> u8 {
    match source {
        "oratory1990" => 0,
        "crinacle" => 1,
        "Rtings" | "Innerfidelity" | "HypetheSonics" => 2,
        _ => 3,
    }
}

fn normalize(s: &str) -> String {
    s.chars().map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { ' ' }).collect::<String>().to_lowercase()
}

/// Поиск: все слова запроса должны встречаться в имени. Ранжирование: точное совпадение →
/// начало имени → любое вхождение; внутри — лучшие измерения (oratory1990, crinacle) и короткие имена.
pub fn search<'a>(entries: &'a [IndexEntry], query: &str, limit: usize) -> Vec<&'a IndexEntry> {
    let q = normalize(query);
    let tokens: Vec<&str> = q.split_whitespace().collect();
    if tokens.is_empty() {
        return Vec::new();
    }
    let joined = tokens.join(" ");
    let mut hits: Vec<(u8, u8, usize, &IndexEntry)> = entries
        .iter()
        .filter_map(|e| {
            let n = normalize(&e.name);
            let words: Vec<&str> = n.split_whitespace().collect();
            let nj = words.join(" ");
            let compact: String = words.concat();
            // «hd6» находит «HD 600», «wh1000» — «WH-1000XM4»
            if !tokens.iter().all(|t| nj.contains(t) || compact.contains(t)) {
                return None;
            }
            let kind = if nj == joined {
                0
            } else if nj.starts_with(&joined) || words.first().map(|w| w.starts_with(tokens[0])).unwrap_or(false) {
                1
            } else {
                2
            };
            Some((kind, source_rank(&e.source), e.name.len(), e))
        })
        .collect();
    hits.sort_by(|a, b| (a.0, a.1, a.2, &a.3.name).cmp(&(b.0, b.1, b.2, &b.3.name)));
    hits.into_iter().take(limit.max(1)).map(|h| h.3).collect()
}

/// Результат разбора профиля.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ParsedProfile {
    pub kind: &'static str,
    pub points: Vec<(f64, f64)>,
    pub preamp_db: f64,
    pub filters: usize,
}

/// Распознать GraphicEQ или ParametricEQ (форматы AutoEq / Equalizer APO / autoeq.app).
pub fn parse_profile(text: &str) -> Result<ParsedProfile, String> {
    if let Some(pts) = parse_graphic_eq(text) {
        return Ok(ParsedProfile { kind: "graphic", filters: 0, preamp_db: 0.0, points: pts });
    }
    let (preamp, filters) = parse_parametric(text);
    if filters.is_empty() {
        return Err("Не похоже на профиль AutoEq: нужна строка «GraphicEQ: …» или строки «Filter N: ON PK Fc …»".into());
    }
    let points = log_grid(192).into_iter().map(|f| (f, filters.iter().map(|flt| flt.db_at(f)).sum::<f64>())).collect();
    Ok(ParsedProfile { kind: "parametric", filters: filters.len(), preamp_db: preamp, points })
}

/// `GraphicEQ: f g; f g; ...` -> точки (не менее 2, отсортированы).
pub fn parse_graphic_eq(text: &str) -> Option<Vec<(f64, f64)>> {
    let lower = text.to_ascii_lowercase();
    let start = lower.find("graphiceq:")? + "graphiceq:".len();
    let body = text[start..].lines().next().unwrap_or("");
    let mut pts: Vec<(f64, f64)> = body
        .split(';')
        .filter_map(|pair| {
            let mut it = pair.split_whitespace();
            let f: f64 = it.next()?.parse().ok()?;
            let g: f64 = it.next()?.parse().ok()?;
            (f.is_finite() && g.is_finite() && f > 0.0 && f <= 100_000.0).then_some((f, g))
        })
        .collect();
    pts.sort_by(|a, b| a.0.total_cmp(&b.0));
    pts.dedup_by(|b, a| (a.0 - b.0).abs() < 1e-9);
    (pts.len() >= 2).then_some(pts)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FilterKind {
    Peak,
    LowShelf,
    HighShelf,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParamFilter {
    pub kind: FilterKind,
    pub fc: f64,
    pub gain_db: f64,
    pub q: f64,
}

impl ParamFilter {
    pub fn db_at(&self, f: f64) -> f64 {
        match self.kind {
            FilterKind::Peak => peaking_db(f, self.fc, self.q, self.gain_db),
            FilterKind::LowShelf => low_shelf_db(f, self.fc, self.q, self.gain_db),
            FilterKind::HighShelf => high_shelf_db(f, self.fc, self.q, self.gain_db),
        }
    }
}

/// Разобрать ParametricEQ: (preamp, фильтры). Выключенные (OFF) и неподдерживаемые фильтры пропускаются.
pub fn parse_parametric(text: &str) -> (f64, Vec<ParamFilter>) {
    let mut preamp = 0.0;
    let mut out = Vec::new();
    for line in text.lines() {
        let t: Vec<&str> = line.split_whitespace().collect();
        if t.is_empty() {
            continue;
        }
        if t[0].eq_ignore_ascii_case("preamp:") {
            if let Some(v) = t.get(1).and_then(|v| v.parse::<f64>().ok()) {
                if v.is_finite() {
                    preamp = v;
                }
            }
            continue;
        }
        if !t[0].eq_ignore_ascii_case("filter") && !t[0].to_ascii_lowercase().starts_with("filter") {
            continue;
        }
        let Some(on_idx) = t.iter().position(|w| w.eq_ignore_ascii_case("on") || w.eq_ignore_ascii_case("off")) else { continue };
        if t[on_idx].eq_ignore_ascii_case("off") {
            continue;
        }
        let Some(kind_word) = t.get(on_idx + 1) else { continue };
        let kind = match kind_word.to_ascii_uppercase().as_str() {
            "PK" | "PEQ" => FilterKind::Peak,
            "LSC" | "LS" | "LSQ" => FilterKind::LowShelf,
            "HSC" | "HS" | "HSQ" => FilterKind::HighShelf,
            _ => continue,
        };
        let num_after = |key: &str| -> Option<f64> {
            let i = t.iter().position(|w| w.eq_ignore_ascii_case(key))?;
            t.get(i + 1)?.parse::<f64>().ok().filter(|v| v.is_finite())
        };
        let (Some(fc), Some(gain)) = (num_after("Fc"), num_after("Gain")) else { continue };
        let q = num_after("Q").unwrap_or(std::f64::consts::FRAC_1_SQRT_2);
        if fc <= 0.0 || q <= 0.0 {
            continue;
        }
        out.push(ParamFilter { kind, fc, gain_db: gain.clamp(-30.0, 30.0), q });
    }
    (preamp, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const INDEX: &str = "# Index\nThis is a list of all equalization profiles.\n\n\
- [1MORE Aero (ANC Off)](./HypetheSonics/GRAS%20RA0045%20in-ear/1MORE%20Aero%20(ANC%20Off)) by HypetheSonics on GRAS RA0045\n\
- [Apple AirPods Pro](./crinacle/711%20in-ear/Apple%20AirPods%20Pro) by crinacle on 711\n\
- [Apple AirPods Pro](./Super%20Review/in-ear/Apple%20AirPods%20Pro) by Super Review\n\
- [Apple AirPods Pro 2](./oratory1990/in-ear/Apple%20AirPods%20Pro%202) by oratory1990\n\
- [Sennheiser HD 600](./oratory1990/over-ear/Sennheiser%20HD%20600) by oratory1990\n\
- [Sennheiser HD 650](./crinacle/GRAS%2043AG-7%20over-ear/Sennheiser%20HD%20650) by crinacle on GRAS 43AG-7\n\
- broken line\n- [No path]() by x\n";

    #[test]
    fn index_lines_parse_including_parentheses_in_path() {
        let e = parse_index(INDEX);
        assert_eq!(e.len(), 6);
        assert_eq!(e[0].name, "1MORE Aero (ANC Off)");
        assert_eq!(e[0].path, "HypetheSonics/GRAS%20RA0045%20in-ear/1MORE%20Aero%20(ANC%20Off)");
        assert_eq!(e[0].source, "HypetheSonics");
        assert_eq!(e[0].rig, "GRAS RA0045");
        assert_eq!(e[2].source, "Super Review");
        assert_eq!(e[2].rig, "");
        assert_eq!(e[4].graphic_eq_url(), "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/results/oratory1990/over-ear/Sennheiser%20HD%20600/Sennheiser%20HD%20600%20GraphicEQ.txt");
        assert_eq!(e[5].label(), "crinacle · GRAS 43AG-7");
    }

    #[test]
    fn search_ranks_exact_then_prefix_then_best_source() {
        let e = parse_index(INDEX);
        let r = search(&e, "airpods pro", 10);
        assert_eq!(r.len(), 3);
        // все три — префиксные совпадения по словам внутри имени; точного нет -> вхождения, лучший источник первым
        assert_eq!(r[0].source, "oratory1990");
        let exact = search(&e, "Apple AirPods Pro", 10);
        assert_eq!(exact[0].name, "Apple AirPods Pro");
        assert_eq!(exact[0].source, "crinacle", "среди точных — лучший источник");
        assert_eq!(exact[2].name, "Apple AirPods Pro 2");
        assert_eq!(search(&e, "hd6", 10).len(), 2);
        assert_eq!(search(&e, "HD-600", 10).len(), 1, "пунктуация игнорируется");
        assert!(search(&e, "   ", 10).is_empty());
        assert!(search(&e, "zzz", 10).is_empty());
        assert_eq!(search(&e, "a", 2).len(), 2);
    }

    #[test]
    fn graphic_eq_parses_real_format() {
        let t = "GraphicEQ: 20 -0.2; 21 -0.2; 45 -0.5; 1000 0.0; 20000 -3.4\r\n";
        let p = parse_profile(t).expect("graphic");
        assert_eq!(p.kind, "graphic");
        assert_eq!(p.points.len(), 5);
        assert_eq!(p.points[0], (20.0, -0.2));
        assert_eq!(p.points[4], (20_000.0, -3.4));
        assert!(parse_graphic_eq("GraphicEQ: 20 1").is_none(), "минимум 2 точки");
        assert!(parse_graphic_eq("graphiceq: 100 1; junk; 200 x; 300 2").map(|v| v.len()) == Some(2));
    }

    #[test]
    fn parametric_eq_parses_autoeq_export() {
        let t = "Preamp: -6.3 dB\nFilter 1: ON LSC Fc 105 Hz Gain 6.5 dB Q 0.70\nFilter 2: ON PK Fc 125 Hz Gain -2.7 dB Q 0.55\nFilter 3: OFF PK Fc 8445 Hz Gain 3.3 dB Q 1.61\nFilter 4: ON HSC Fc 10000 Hz Gain -3.1 dB Q 0.70\nFilter 5: ON BP Fc 1 Hz Gain 1 dB Q 1\n";
        let (pre, f) = parse_parametric(t);
        assert_eq!(pre, -6.3);
        assert_eq!(f.len(), 3, "OFF и неизвестный тип пропущены");
        assert_eq!(f[0].kind, FilterKind::LowShelf);
        let p = parse_profile(t).expect("param");
        assert_eq!(p.kind, "parametric");
        assert_eq!(p.filters, 3);
        assert_eq!(p.preamp_db, -6.3);
        // низ поднят шельфом, верх опущен
        let lo = p.points.first().map(|x| x.1).unwrap_or(0.0);
        let hi = p.points.last().map(|x| x.1).unwrap_or(0.0);
        assert!(lo > 3.0, "lo {lo}");
        assert!(hi < -2.5, "hi {hi}");
        assert!(parse_profile("hello world").is_err());
    }
}
