//! Типизированный клиент всех эндпоинтов `2_Katya_Assistant/src/web_ui.go` (порт :8088).
//!
//! | метод | путь | тело запроса | ответ |
//! |---|---|---|---|
//! | GET | /api/status | — | [`StationStatus`] |
//! | GET | /api/models[?refresh=1] | — | [`ModelsResponse`] |
//! | GET/POST | /api/config | [`ConfigUpdate`] | [`StationConfig`] / [`OkResponse`] |
//! | GET/POST | /api/volume | [`VolumeRequest`] | [`VolumeInfo`] |
//! | GET/POST | /api/memory | [`MemoryFacts`] | [`MemoryFacts`] / [`MemorySaveResponse`] |
//! | POST | /api/ask | [`AskRequest`] | [`AskResponse`] |
//! | POST | /api/say | [`SayRequest`] | [`OkResponse`] |
//! | POST | /api/stop, /api/clear | — | [`OkResponse`] |
//! | GET | /api/logs | — | text/plain |
//!
//! Секрет `opencode_key` намеренно **не моделируется** и никуда не сохраняется.

use crate::http::{self, HttpError, HttpResponse};
use crate::streamer::Target;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

pub const CONNECT_TIMEOUT: Duration = Duration::from_millis(1500);
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(6);
/// LLM + MCP-поиск + TTS на Станции могут занять до 40 с (см. `handleAsk`).
pub const ASK_TIMEOUT: Duration = Duration::from_secs(45);
pub const SAY_TIMEOUT: Duration = Duration::from_secs(45);
/// `?refresh=1` ходит со Станции в интернет за списком моделей.
pub const MODELS_TIMEOUT: Duration = Duration::from_secs(20);

/// Go сериализует nil-слайсы/мапы как `null` — превращаем их в пустые коллекции.
fn null_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// `pc_audio` внутри `/api/status` (`PCAudioReceiver.Status()`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PcAudioStatus {
    pub port: i64,
    pub active: bool,
    pub ducking: bool,
    pub packets: u64,
    #[serde(deserialize_with = "null_default")]
    pub sender: String,
}

/// `GET /api/status`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StationStatus {
    pub version: String,
    pub model: String,
    pub voice: String,
    pub auto_whisper: bool,
    pub volume: i64,
    pub mic_muted: bool,
    pub alice_state: String,
    pub vqe_aec: bool,
    pub vqe_rms: i64,
    pub vqe_gain: f64,
    pub mem_avail_mb: i64,
    pub swap_free_mb: i64,
    pub mcp_tools: i64,
    pub pc_audio: PcAudioStatus,
    pub facts_count: i64,
    pub time: String,
}

impl StationStatus {
    pub fn is_katya(&self) -> bool {
        self.version.contains("Katya")
    }
}

/// `GET /api/models` -> `{"models": [...], "error"?: "..."}`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelsResponse {
    #[serde(default, deserialize_with = "null_default")]
    pub models: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Элемент `mcp_servers` (`MCPServerConfig` в `mcp.go`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct McpServerConfig {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub url: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty", deserialize_with = "null_default")]
    pub headers: BTreeMap<String, String>,
}

/// `GET /api/config` (поля `Config` из `main.go`, без секрета `opencode_key`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StationConfig {
    pub opencode_url: String,
    pub opencode_model: String,
    pub opencode_session: String,
    pub voice: String,
    pub system_prompt: String,
    pub auto_whisper: bool,
    pub vqe_gain: f64,
    pub web_addr: String,
    pub pc_audio_port: i64,
    pub memory_file: String,
    #[serde(deserialize_with = "null_default")]
    pub mcp_servers: Vec<McpServerConfig>,
}

/// `POST /api/config`: пустые строки Go игнорирует, поэтому не сериализуем их вовсе;
/// `mcp_servers: Some(vec![])` явно очищает список, `None` — не трогает.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ConfigUpdate {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub opencode_model: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub voice: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub system_prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_whisper: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_servers: Option<Vec<McpServerConfig>>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct VolumeInfo {
    #[serde(default)]
    pub volume: i64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct VolumeRequest {
    pub percent: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MemoryFacts {
    #[serde(default, deserialize_with = "null_default")]
    pub facts: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MemorySaveResponse {
    #[serde(default)]
    pub ok: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub facts: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AskRequest {
    pub query: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AskResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SayRequest {
    pub text: String,
    pub whisper: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OkResponse {
    #[serde(default)]
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug)]
pub enum ApiError {
    NoTarget,
    Http(HttpError),
    Status { code: u16, body: String },
    Json(String),
    Station(String),
    InvalidArgument(String),
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApiError::NoTarget => write!(f, "Станция не выбрана — нажмите «Найти Станцию»"),
            ApiError::Http(e) => write!(f, "{e}"),
            ApiError::Status { code, body } => {
                if body.is_empty() {
                    write!(f, "HTTP {code}")
                } else {
                    write!(f, "HTTP {code}: {body}")
                }
            }
            ApiError::Json(e) => write!(f, "неожиданный формат ответа: {e}"),
            ApiError::Station(e) => write!(f, "{e}"),
            ApiError::InvalidArgument(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ApiError {}

impl From<HttpError> for ApiError {
    fn from(e: HttpError) -> Self {
        ApiError::Http(e)
    }
}

fn check_status(resp: HttpResponse) -> Result<HttpResponse, ApiError> {
    if resp.status == 200 {
        Ok(resp)
    } else {
        let mut body = resp.text().trim().to_string();
        if body.chars().count() > 300 {
            body = body.chars().take(300).collect::<String>() + "…";
        }
        Err(ApiError::Status { code: resp.status, body })
    }
}

fn decode<T: DeserializeOwned>(resp: &HttpResponse) -> Result<T, ApiError> {
    serde_json::from_slice(&resp.body).map_err(|e| ApiError::Json(e.to_string()))
}

/// Запросить `/api/status` по явному адресу (использует монитор и автопоиск).
pub fn fetch_status(addr: SocketAddr, connect_timeout: Duration, timeout: Duration) -> Result<StationStatus, ApiError> {
    let resp = check_status(http::request(addr, "GET", "/api/status", None, connect_timeout, timeout)?)?;
    decode(&resp)
}

/// Клиент API Станции. Адрес берётся из общей атомарной ячейки [`Target`] — после автопоиска
/// все следующие запросы автоматически идут на новый IP.
pub struct StationApiClient {
    target: Arc<Target>,
    connect_timeout: Duration,
}

impl StationApiClient {
    pub fn new(target: Arc<Target>) -> Self {
        Self { target, connect_timeout: CONNECT_TIMEOUT }
    }

    pub fn with_connect_timeout(mut self, t: Duration) -> Self {
        self.connect_timeout = t;
        self
    }

    fn addr(&self) -> Result<SocketAddr, ApiError> {
        self.target.get().map(|t| t.http_addr()).ok_or(ApiError::NoTarget)
    }

    fn call(&self, method: &str, path: &str, body: Option<&[u8]>, timeout: Duration) -> Result<HttpResponse, ApiError> {
        let addr = self.addr()?;
        check_status(http::request(addr, method, path, body, self.connect_timeout, timeout)?)
    }

    fn get_json<T: DeserializeOwned>(&self, path: &str, timeout: Duration) -> Result<T, ApiError> {
        decode(&self.call("GET", path, None, timeout)?)
    }

    fn post_json<B: Serialize, T: DeserializeOwned>(&self, path: &str, body: &B, timeout: Duration) -> Result<T, ApiError> {
        let raw = serde_json::to_vec(body).map_err(|e| ApiError::Json(e.to_string()))?;
        decode(&self.call("POST", path, Some(&raw), timeout)?)
    }

    pub fn status(&self) -> Result<StationStatus, ApiError> {
        self.get_json("/api/status", DEFAULT_TIMEOUT)
    }

    pub fn models(&self, refresh: bool) -> Result<ModelsResponse, ApiError> {
        if refresh {
            self.get_json("/api/models?refresh=1", MODELS_TIMEOUT)
        } else {
            self.get_json("/api/models", MODELS_TIMEOUT)
        }
    }

    pub fn config(&self) -> Result<StationConfig, ApiError> {
        self.get_json("/api/config", DEFAULT_TIMEOUT)
    }

    pub fn set_config(&self, upd: &ConfigUpdate) -> Result<OkResponse, ApiError> {
        let r: OkResponse = self.post_json("/api/config", upd, DEFAULT_TIMEOUT)?;
        if let Some(e) = r.error.clone() {
            return Err(ApiError::Station(e));
        }
        Ok(r)
    }

    pub fn volume(&self) -> Result<VolumeInfo, ApiError> {
        self.get_json("/api/volume", DEFAULT_TIMEOUT)
    }

    pub fn set_volume(&self, percent: i64) -> Result<VolumeInfo, ApiError> {
        self.post_json("/api/volume", &VolumeRequest { percent: percent.clamp(0, 100) }, DEFAULT_TIMEOUT)
    }

    pub fn memory(&self) -> Result<MemoryFacts, ApiError> {
        self.get_json("/api/memory", DEFAULT_TIMEOUT)
    }

    pub fn set_memory(&self, facts: Vec<String>) -> Result<MemorySaveResponse, ApiError> {
        let facts: Vec<String> = facts.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        self.post_json("/api/memory", &MemoryFacts { facts }, DEFAULT_TIMEOUT)
    }

    pub fn ask(&self, query: &str) -> Result<AskResponse, ApiError> {
        let q = query.trim();
        if q.is_empty() {
            return Err(ApiError::InvalidArgument("пустой вопрос".into()));
        }
        let r: AskResponse = self.post_json("/api/ask", &AskRequest { query: q.to_string() }, ASK_TIMEOUT)?;
        if let Some(e) = r.error.clone() {
            return Err(ApiError::Station(e));
        }
        Ok(r)
    }

    pub fn say(&self, text: &str, whisper: bool) -> Result<OkResponse, ApiError> {
        let t = text.trim();
        if t.is_empty() {
            return Err(ApiError::InvalidArgument("пустой текст".into()));
        }
        let r: OkResponse = self.post_json("/api/say", &SayRequest { text: t.to_string(), whisper }, SAY_TIMEOUT)?;
        if let Some(e) = r.error.clone() {
            return Err(ApiError::Station(e));
        }
        Ok(r)
    }

    pub fn stop(&self) -> Result<OkResponse, ApiError> {
        decode(&self.call("POST", "/api/stop", Some(b"{}"), DEFAULT_TIMEOUT)?)
    }

    pub fn clear(&self) -> Result<OkResponse, ApiError> {
        decode(&self.call("POST", "/api/clear", Some(b"{}"), DEFAULT_TIMEOUT)?)
    }

    pub fn logs(&self) -> Result<String, ApiError> {
        Ok(self.call("GET", "/api/logs", None, DEFAULT_TIMEOUT)?.text())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::streamer::StationTarget;
    use std::io::{Read, Write};
    use std::net::{Ipv4Addr, TcpListener};
    use std::sync::Mutex;
    use std::thread;

    /// Реальный ответ `handleStatus` (порядок ключей Go-мапы — алфавитный).
    pub(crate) const STATUS_JSON: &str = r#"{"alice_state":"IDLE","auto_whisper":true,"facts_count":3,"mcp_tools":2,"mem_avail_mb":61,"mic_muted":false,"model":"claude-haiku-5-5","pc_audio":{"active":true,"ducking":false,"packets":123456,"port":17788,"sender":"192.168.0.23"},"swap_free_mb":40,"time":"13:17:05","version":"Katya v5.3","voice":"shitova.gpu","volume":45,"vqe_aec":true,"vqe_gain":28,"vqe_rms":812}"#;

    #[test]
    fn status_json_matches_web_ui_go() {
        let s: StationStatus = serde_json::from_str(STATUS_JSON).expect("status");
        assert!(s.is_katya());
        assert_eq!(s.volume, 45);
        assert_eq!(s.alice_state, "IDLE");
        assert!(s.vqe_aec);
        assert_eq!(s.vqe_rms, 812);
        assert_eq!(s.vqe_gain, 28.0);
        assert_eq!(s.pc_audio.port, 17788);
        assert_eq!(s.pc_audio.sender, "192.168.0.23");
        assert_eq!(s.pc_audio.packets, 123_456);
        assert_eq!(s.mem_avail_mb, 61);
        assert_eq!(s.time, "13:17:05");
        // round-trip
        let back: StationStatus = serde_json::from_str(&serde_json::to_string(&s).expect("ser")).expect("de");
        assert_eq!(back, s);
        // неполный/старый формат не ломает парсер
        let old: StationStatus = serde_json::from_str(r#"{"version":"Katya v4","volume":10,"extra":[1,2]}"#).expect("old");
        assert_eq!(old.volume, 10);
        assert_eq!(old.pc_audio, PcAudioStatus::default());
    }

    #[test]
    fn config_with_null_mcp_and_without_secret() {
        let raw = r#"{"opencode_url":"https://opencode.ai/zen/go/v1/chat/completions","opencode_key":"","opencode_model":"claude-haiku-5-5","opencode_session":"katya-station-01","voice":"jane","system_prompt":"Ты Катя","kws_bin":"/x","kws_dir":"/y","loop_play_dev":"plughw:1,0,0","loop_cap_dev":"plughw:1,1,0","spk_dev":"soft_volume","ca_file":"/c","vqe_gain":28,"auto_whisper":true,"web_addr":":8088","pc_audio_port":17788,"memory_file":"/bkupgrade/katya/memory.json","mcp_servers":null}"#;
        let c: StationConfig = serde_json::from_str(raw).expect("cfg");
        assert_eq!(c.voice, "jane");
        assert!(c.mcp_servers.is_empty());
        assert_eq!(c.pc_audio_port, 17788);
        let out = serde_json::to_string(&c).expect("ser");
        assert!(!out.contains("opencode_key"), "секрет не должен утекать");

        let raw2 = r#"{"mcp_servers":[{"name":"searx","url":"http://vps:3847/mcp","headers":{"Authorization":"Bearer X"}},{"name":"b","url":"http://b/mcp","headers":null}]}"#;
        let c2: StationConfig = serde_json::from_str(raw2).expect("cfg2");
        assert_eq!(c2.mcp_servers.len(), 2);
        assert_eq!(c2.mcp_servers[0].headers.get("Authorization").map(String::as_str), Some("Bearer X"));
        assert!(c2.mcp_servers[1].headers.is_empty());
        // omitempty как в Go
        let s = serde_json::to_string(&c2.mcp_servers[1]).expect("ser");
        assert_eq!(s, r#"{"name":"b","url":"http://b/mcp"}"#);
    }

    #[test]
    fn config_update_omits_empty_fields_like_go_expects() {
        let u = ConfigUpdate { voice: "zahar".into(), auto_whisper: Some(false), ..Default::default() };
        assert_eq!(serde_json::to_string(&u).expect("ser"), r#"{"voice":"zahar","auto_whisper":false}"#);
        let clear = ConfigUpdate { mcp_servers: Some(vec![]), ..Default::default() };
        assert_eq!(serde_json::to_string(&clear).expect("ser"), r#"{"mcp_servers":[]}"#);
        let full: ConfigUpdate = serde_json::from_str(r#"{"opencode_model":"m","voice":"v","system_prompt":"p","auto_whisper":true,"mcp_servers":[{"name":"n","url":"u"}]}"#).expect("de");
        assert_eq!(full.mcp_servers.as_ref().map(Vec::len), Some(1));
    }

    #[test]
    fn small_payloads_roundtrip() {
        assert_eq!(serde_json::to_string(&VolumeRequest { percent: 55 }).expect("s"), r#"{"percent":55}"#);
        assert_eq!(serde_json::from_str::<VolumeInfo>(r#"{"volume":35}"#).expect("d").volume, 35);
        assert_eq!(serde_json::to_string(&MemoryFacts { facts: vec!["a".into()] }).expect("s"), r#"{"facts":["a"]}"#);
        assert!(serde_json::from_str::<MemoryFacts>(r#"{"facts":null}"#).expect("d").facts.is_empty());
        let m: MemorySaveResponse = serde_json::from_str(r#"{"ok":true,"facts":["x","y"]}"#).expect("d");
        assert!(m.ok && m.facts.len() == 2);
        assert_eq!(serde_json::to_string(&AskRequest { query: "погода".into() }).expect("s"), r#"{"query":"погода"}"#);
        let a: AskResponse = serde_json::from_str(r#"{"reply":"Солнечно"}"#).expect("d");
        assert_eq!(a.reply.as_deref(), Some("Солнечно"));
        let e: AskResponse = serde_json::from_str(r#"{"error":"llm down"}"#).expect("d");
        assert_eq!(e.error.as_deref(), Some("llm down"));
        assert_eq!(serde_json::to_string(&SayRequest { text: "привет".into(), whisper: true }).expect("s"), r#"{"text":"привет","whisper":true}"#);
        assert!(serde_json::from_str::<OkResponse>(r#"{"ok":true}"#).expect("d").ok);
        let models: ModelsResponse = serde_json::from_str(r#"{"models":["claude-haiku-5-5"],"error":"timeout"}"#).expect("d");
        assert_eq!(models.models.len(), 1);
        assert_eq!(models.error.as_deref(), Some("timeout"));
    }

    /// Мок-сервер, имитирующий `web_ui.go` (включая chunked для больших ответов и 400 для пустых тел).
    pub(crate) fn spawn_mock_katya(requests: Arc<Mutex<Vec<String>>>) -> std::net::SocketAddr {
        let l = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = l.local_addr().expect("addr");
        thread::spawn(move || {
            for conn in l.incoming() {
                let Ok(mut s) = conn else { continue };
                let reqs = requests.clone();
                thread::spawn(move || {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        let Ok(n) = s.read(&mut chunk) else { return };
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(he) = crate::http::find_header_end(&buf) {
                            let head = String::from_utf8_lossy(&buf[..he]).to_string();
                            let cl = head
                                .lines()
                                .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0)))
                                .unwrap_or(0);
                            if buf.len() >= he + cl {
                                let body = String::from_utf8_lossy(&buf[he..he + cl]).to_string();
                                let line = head.lines().next().unwrap_or("").to_string();
                                reqs.lock().unwrap_or_else(|p| p.into_inner()).push(format!("{line} {body}"));
                                let (code, ctype, payload) = route(&line, &body);
                                let resp = if payload.len() > 64 {
                                    format!("HTTP/1.1 {code}\r\nContent-Type: {ctype}\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{payload}\r\n0\r\n\r\n", payload.len())
                                } else {
                                    format!("HTTP/1.1 {code}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\n\r\n{payload}", payload.len())
                                };
                                let _ = s.write_all(resp.as_bytes());
                                return;
                            }
                        }
                    }
                });
            }
        });
        addr
    }

    fn route(line: &str, body: &str) -> (&'static str, &'static str, String) {
        let json = "application/json; charset=utf-8";
        let path = line.split_whitespace().nth(1).unwrap_or("");
        let post = line.starts_with("POST");
        match path {
            "/api/status" => ("200 OK", json, format!("{STATUS_JSON}\n")),
            "/api/models" => ("200 OK", json, r#"{"models":["a","b"]}"#.into()),
            "/api/models?refresh=1" => ("200 OK", json, r#"{"models":["a","b","c"]}"#.into()),
            "/api/config" if post => ("200 OK", json, r#"{"ok":true}"#.into()),
            "/api/config" => ("200 OK", json, r#"{"opencode_key":"","opencode_model":"a","voice":"jane","mcp_servers":null,"auto_whisper":true}"#.into()),
            "/api/volume" if post => {
                let v: VolumeRequest = serde_json::from_str(body).unwrap_or_default();
                ("200 OK", json, format!(r#"{{"volume":{}}}"#, (v.percent as f64 / 5.0).round() as i64 * 5))
            }
            "/api/volume" => ("200 OK", json, r#"{"volume":45}"#.into()),
            "/api/memory" if post => ("200 OK", json, format!(r#"{{"ok":true,"facts":{}}}"#, serde_json::from_str::<MemoryFacts>(body).map(|m| serde_json::to_string(&m.facts).unwrap_or_default()).unwrap_or_else(|_| "[]".into()))),
            "/api/memory" => ("200 OK", json, r#"{"facts":null}"#.into()),
            "/api/ask" => {
                let q: AskRequest = serde_json::from_str(body).unwrap_or_default();
                if q.query.trim().is_empty() {
                    ("400 Bad Request", "text/plain; charset=utf-8", "empty query\n".into())
                } else {
                    ("200 OK", json, format!(r#"{{"reply":"Ответ на: {}"}}"#, q.query))
                }
            }
            "/api/say" => ("200 OK", json, r#"{"ok":true}"#.into()),
            "/api/stop" | "/api/clear" => ("200 OK", json, r#"{"ok":true}"#.into()),
            "/api/logs" => ("200 OK", "text/plain; charset=utf-8", "2026/12/10 [WEB] Katya Control Panel listening\n2026/12/10 [PC-AUDIO] Stream started".into()),
            _ => ("404 Not Found", "text/plain", "404 page not found\n".into()),
        }
    }

    #[test]
    fn client_talks_to_mock_station_end_to_end() {
        let reqs = Arc::new(Mutex::new(Vec::new()));
        let addr = spawn_mock_katya(reqs.clone());
        let target = Arc::new(Target::new());
        let api = StationApiClient::new(target.clone());
        assert!(matches!(api.status(), Err(ApiError::NoTarget)));
        target.set(StationTarget::new(Ipv4Addr::LOCALHOST, addr.port(), 17788));

        let st = api.status().expect("status");
        assert!(st.is_katya());
        assert_eq!(api.models(false).expect("m").models, vec!["a", "b"]);
        assert_eq!(api.models(true).expect("m").models.len(), 3);
        let cfg = api.config().expect("cfg");
        assert_eq!(cfg.voice, "jane");
        assert!(api.set_config(&ConfigUpdate { voice: "oksana".into(), ..Default::default() }).expect("set").ok);
        assert_eq!(api.volume().expect("v").volume, 45);
        assert_eq!(api.set_volume(62).expect("v").volume, 60);
        assert_eq!(api.set_volume(500).expect("v").volume, 100);
        assert!(api.memory().expect("mem").facts.is_empty());
        let saved = api.set_memory(vec![" люблю джаз ".into(), "".into()]).expect("mem");
        assert_eq!(saved.facts, vec!["люблю джаз"]);
        assert_eq!(api.ask("погода").expect("ask").reply.as_deref(), Some("Ответ на: погода"));
        assert!(matches!(api.ask("  "), Err(ApiError::InvalidArgument(_))));
        assert!(api.say("привет", true).expect("say").ok);
        assert!(api.stop().expect("stop").ok);
        assert!(api.clear().expect("clear").ok);
        assert!(api.logs().expect("logs").contains("[PC-AUDIO]"));

        let log = reqs.lock().unwrap_or_else(|p| p.into_inner()).clone();
        assert!(log.iter().any(|l| l.starts_with("POST /api/config HTTP/1.1") && l.ends_with(r#"{"voice":"oksana"}"#)));
        assert!(log.iter().any(|l| l.ends_with(r#"{"text":"привет","whisper":true}"#)));
        assert!(log.iter().any(|l| l.ends_with(r#"{"percent":100}"#)));
    }
}
