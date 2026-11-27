package main

import (
	"context"
	"encoding/json"
	"fmt"
	"log"
	"net/http"
	"os"
	"sort"
	"strings"
	"sync"
	"time"
)

type WebPanel struct {
	addr         string
	cfgPath      string
	cfgMu        *sync.RWMutex
	cfg          *Config
	httpClient   *http.Client
	quasar       *QuasarIPC
	mem          *MemoryStore
	pcAudio      *PCAudioReceiver
	mcp          *MCPManager
	askAndSpeak  func(query string) (string, error)
	sayText      func(text string) error
	stopSpeaking func()
	clearHistory func()

	modelsMu    sync.Mutex
	cachedMods  []string
	cachedUntil time.Time
}

func startWebPanel(wp *WebPanel) {
	if wp.addr == "" {
		wp.addr = ":8088"
	}
	mux := http.NewServeMux()
	mux.HandleFunc("/", wp.handleIndex)
	mux.HandleFunc("/api/status", wp.handleStatus)
	mux.HandleFunc("/api/models", wp.handleModels)
	mux.HandleFunc("/api/config", wp.handleConfig)
	mux.HandleFunc("/api/volume", wp.handleVolume)
	mux.HandleFunc("/api/memory", wp.handleMemory)
	mux.HandleFunc("/api/ask", wp.handleAsk)
	mux.HandleFunc("/api/say", wp.handleSay)
	mux.HandleFunc("/api/stop", wp.handleStop)
	mux.HandleFunc("/api/clear", wp.handleClear)
	mux.HandleFunc("/api/logs", wp.handleLogs)

	go func() {
		log.Printf("[WEB] Katya Control Panel listening on http://0.0.0.0%s", wp.addr)
		if err := http.ListenAndServe(wp.addr, mux); err != nil {
			log.Printf("[WEB] server err: %v", err)
		}
	}()
}

func writeJSON(w http.ResponseWriter, v any) {
	w.Header().Set("Content-Type", "application/json; charset=utf-8")
	_ = json.NewEncoder(w).Encode(v)
}

func readMemInfoMB() (availMB, swapFreeMB int) {
	b, err := os.ReadFile("/proc/meminfo")
	if err != nil {
		return 0, 0
	}
	for _, ln := range strings.Split(string(b), "\n") {
		if strings.HasPrefix(ln, "MemAvailable:") {
			var kb int
			_, _ = fmt.Sscanf(ln, "MemAvailable: %d kB", &kb)
			availMB = kb / 1024
		} else if strings.HasPrefix(ln, "SwapFree:") {
			var kb int
			_, _ = fmt.Sscanf(ln, "SwapFree: %d kB", &kb)
			swapFreeMB = kb / 1024
		}
	}
	return
}

func (wp *WebPanel) handleStatus(w http.ResponseWriter, r *http.Request) {
	wp.cfgMu.RLock()
	c := *wp.cfg
	wp.cfgMu.RUnlock()
	mcpTools := 0
	if wp.mcp != nil {
		mcpTools = len(wp.mcp.ToolDefs())
	}
	availMB, swapMB := readMemInfoMB()
	writeJSON(w, map[string]any{
		"version":      "Katya v5.3",
		"model":        c.OpenCodeModel,
		"voice":        c.Voice,
		"auto_whisper": c.AutoWhisper,
		"volume":       wp.quasar.GetVolume(),
		"mic_muted":    wp.quasar.IsMicMuted(),
		"alice_state":  wp.quasar.AliceStateName(),
		"vqe_aec":      wp.quasar.vqeConnected.Load(),
		"vqe_rms":      wp.quasar.vqeLiveRMS.Load(),
		"vqe_gain":     float64(wp.quasar.vqeLiveGainX10.Load()) / 10.0,
		"mem_avail_mb": availMB,
		"swap_free_mb": swapMB,
		"mcp_tools":    mcpTools,
		"pc_audio":     wp.pcAudio.Status(),
		"facts_count":  len(wp.mem.List()),
		"time":         time.Now().Format("15:04:05"),
	})
}

func (wp *WebPanel) handleModels(w http.ResponseWriter, r *http.Request) {
	force := r.URL.Query().Get("refresh") == "1"
	wp.modelsMu.Lock()
	if !force && len(wp.cachedMods) > 0 && time.Now().Before(wp.cachedUntil) {
		mods := make([]string, len(wp.cachedMods))
		copy(mods, wp.cachedMods)
		wp.modelsMu.Unlock()
		writeJSON(w, map[string]any{"models": mods})
		return
	}
	wp.modelsMu.Unlock()

	wp.cfgMu.RLock()
	c := *wp.cfg
	wp.cfgMu.RUnlock()

	modelsURL := strings.Replace(c.OpenCodeURL, "/chat/completions", "/models", 1)
	if !strings.HasSuffix(modelsURL, "/models") {
		modelsURL = "https://opencode.ai/zen/go/v1/models"
	}

	req, err := http.NewRequestWithContext(r.Context(), "GET", modelsURL, nil)
	if err != nil {
		writeJSON(w, map[string]any{"models": []string{c.OpenCodeModel}, "error": err.Error()})
		return
	}
	req.Header.Set("Authorization", "Bearer "+c.OpenCodeKey)
	req.Header.Set("User-Agent", "opencode/1.0")

	resp, err := wp.httpClient.Do(req)
	if err != nil {
		writeJSON(w, map[string]any{"models": []string{c.OpenCodeModel}, "error": err.Error()})
		return
	}
	defer resp.Body.Close()

	var parsed struct {
		Data []struct {
			ID string `json:"id"`
		} `json:"data"`
	}
	if err := json.NewDecoder(resp.Body).Decode(&parsed); err != nil {
		writeJSON(w, map[string]any{"models": []string{c.OpenCodeModel}, "error": err.Error()})
		return
	}

	var mods []string
	hasCur := false
	for _, m := range parsed.Data {
		id := strings.TrimSpace(m.ID)
		if id == "" || strings.Contains(strings.ToLower(id), "embedding") {
			continue
		}
		if id == c.OpenCodeModel {
			hasCur = true
		}
		mods = append(mods, id)
	}
	if !hasCur && c.OpenCodeModel != "" {
		mods = append(mods, c.OpenCodeModel)
	}
	sort.Strings(mods)

	wp.modelsMu.Lock()
	wp.cachedMods = mods
	wp.cachedUntil = time.Now().Add(10 * time.Minute)
	wp.modelsMu.Unlock()

	writeJSON(w, map[string]any{"models": mods})
}

func (wp *WebPanel) handleStop(w http.ResponseWriter, r *http.Request) {
	if wp.stopSpeaking != nil {
		wp.stopSpeaking()
	}
	wp.quasar.CancelAlice()
	writeJSON(w, map[string]any{"ok": true})
}

func (wp *WebPanel) handleClear(w http.ResponseWriter, r *http.Request) {
	if wp.clearHistory != nil {
		wp.clearHistory()
	}
	writeJSON(w, map[string]any{"ok": true})
}

func (wp *WebPanel) handleConfig(w http.ResponseWriter, r *http.Request) {
	if r.Method == "GET" {
		wp.cfgMu.RLock()
		c := *wp.cfg
		wp.cfgMu.RUnlock()
		c.OpenCodeKey = ""
		writeJSON(w, c)
		return
	}
	if r.Method == "POST" {
		var upd struct {
			OpenCodeModel string            `json:"opencode_model"`
			Voice         string            `json:"voice"`
			SystemPrompt  string            `json:"system_prompt"`
			AutoWhisper   *bool             `json:"auto_whisper"`
			MCPServers    []MCPServerConfig `json:"mcp_servers"`
		}
		if err := json.NewDecoder(r.Body).Decode(&upd); err != nil {
			http.Error(w, err.Error(), 400)
			return
		}
		wp.cfgMu.Lock()
		if upd.OpenCodeModel != "" {
			wp.cfg.OpenCodeModel = upd.OpenCodeModel
		}
		if upd.Voice != "" {
			wp.cfg.Voice = upd.Voice
		}
		if upd.SystemPrompt != "" {
			wp.cfg.SystemPrompt = upd.SystemPrompt
		}
		if upd.AutoWhisper != nil {
			wp.cfg.AutoWhisper = *upd.AutoWhisper
		}
		if upd.MCPServers != nil {
			wp.cfg.MCPServers = upd.MCPServers
		}
		b, _ := json.MarshalIndent(wp.cfg, "", "  ")
		_ = os.WriteFile(wp.cfgPath+".tmp", b, 0644)
		_ = os.Rename(wp.cfgPath+".tmp", wp.cfgPath)
		srvs := wp.cfg.MCPServers
		wp.cfgMu.Unlock()
		if wp.mcp != nil && len(srvs) > 0 {
			go wp.mcp.discoverAll(srvs)
		}
		writeJSON(w, map[string]any{"ok": true})
	}
}

func (wp *WebPanel) handleVolume(w http.ResponseWriter, r *http.Request) {
	if r.Method != "POST" {
		writeJSON(w, map[string]any{"volume": wp.quasar.GetVolume()})
		return
	}
	var req struct {
		Percent int `json:"percent"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		http.Error(w, err.Error(), 400)
		return
	}
	v := wp.quasar.SetVolume(req.Percent)
	writeJSON(w, map[string]any{"volume": v})
}

func (wp *WebPanel) handleMemory(w http.ResponseWriter, r *http.Request) {
	if r.Method == "GET" {
		writeJSON(w, map[string]any{"facts": wp.mem.List()})
		return
	}
	if r.Method == "POST" {
		var req struct {
			Facts []string `json:"facts"`
		}
		if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
			http.Error(w, err.Error(), 400)
			return
		}
		wp.mem.SetAll(req.Facts)
		writeJSON(w, map[string]any{"ok": true, "facts": wp.mem.List()})
	}
}

func (wp *WebPanel) handleAsk(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Query string `json:"query"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil || strings.TrimSpace(req.Query) == "" {
		http.Error(w, "empty query", 400)
		return
	}
	ctx, cancel := context.WithTimeout(r.Context(), 40*time.Second)
	defer cancel()
	_ = ctx
	reply, err := wp.askAndSpeak(req.Query)
	if err != nil {
		writeJSON(w, map[string]any{"error": err.Error()})
		return
	}
	writeJSON(w, map[string]any{"reply": reply})
}

func (wp *WebPanel) handleSay(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Text    string `json:"text"`
		Whisper bool   `json:"whisper"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil || strings.TrimSpace(req.Text) == "" {
		http.Error(w, "empty text", 400)
		return
	}
	txt := req.Text
	if req.Whisper && !strings.Contains(txt, "is_whisper") {
		txt = `<speaker is_whisper="true">` + txt
	}
	if err := wp.sayText(txt); err != nil {
		writeJSON(w, map[string]any{"error": err.Error()})
		return
	}
	writeJSON(w, map[string]any{"ok": true})
}

func (wp *WebPanel) handleLogs(w http.ResponseWriter, r *http.Request) {
	b, err := os.ReadFile("/tmp/katya.log")
	if err != nil {
		w.Write([]byte(""))
		return
	}
	lines := strings.Split(string(b), "\n")
	if len(lines) > 70 {
		lines = lines[len(lines)-70:]
	}
	w.Header().Set("Content-Type", "text/plain; charset=utf-8")
	_, _ = w.Write([]byte(strings.Join(lines, "\n")))
}

func (wp *WebPanel) handleIndex(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("Content-Type", "text/html; charset=utf-8")
	_, _ = w.Write([]byte(webPanelHTML))
}

const webPanelHTML = `<!doctype html>
<html lang="ru">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Катя v5.1 — Станция Лайт</title>
<style>
:root{
  --bg:#0b0e14;--surface:#131823;--surface2:#0f141e;--border:#232c3f;
  --text:#eef2f8;--muted:#8895ad;--accent:#34d399;--accent-bg:rgba(52,211,153,.12);
  --violet:#a78bfa;--danger:#f87171;--danger-bg:rgba(248,113,113,.14);
}
*{box-sizing:border-box;min-width:0}
html,body{margin:0;padding:0;width:100%;overflow-x:hidden;background:var(--bg);color:var(--text);font:14px/1.5 -apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif}
.wrap{max-width:960px;width:100%;margin:0 auto;padding:20px 16px 40px;display:flex;flex-direction:column;gap:14px}
.topbar{display:flex;justify-content:space-between;align-items:center;flex-wrap:wrap;gap:10px}
.brand{display:flex;align-items:center;gap:10px}
.dot{width:10px;height:10px;border-radius:50%;background:var(--accent);box-shadow:0 0 10px var(--accent)}
h1{margin:0;font-size:19px;font-weight:700;letter-spacing:-.01em}
.badge{font-size:11px;padding:2px 8px;border-radius:99px;background:var(--accent-bg);color:var(--accent);font-weight:600}
.actions{display:flex;gap:8px;flex-wrap:wrap}
.stats{display:grid;grid-template-columns:repeat(auto-fit,minmax(140px,1fr));gap:10px;width:100%}
.stat{background:var(--surface);border:1px solid var(--border);border-radius:12px;padding:10px 12px}
.stat-k{font-size:11px;color:var(--muted);text-transform:uppercase;letter-spacing:.05em}
.stat-v{font-size:15px;font-weight:700;margin-top:2px;color:var(--text);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.stat-v.ok{color:var(--accent)}
.card{background:var(--surface);border:1px solid var(--border);border-radius:14px;padding:16px;width:100%;overflow:hidden}
.card-h{display:flex;justify-content:space-between;align-items:center;margin-bottom:12px;gap:8px}
.card h2{margin:0;font-size:13px;font-weight:700;color:var(--violet);text-transform:uppercase;letter-spacing:.05em}
.grid2{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:14px;width:100%}
@media(max-width:720px){.grid2{grid-template-columns:minmax(0,1fr)}}
.row{display:flex;gap:8px;align-items:center;width:100%}
.field{display:flex;flex-direction:column;gap:5px;width:100%}
label{font-size:12px;color:var(--muted);font-weight:500}
input[type=text],input:not([type]),select,textarea{
  width:100%;max-width:100%;background:var(--surface2);color:var(--text);
  border:1px solid var(--border);border-radius:9px;padding:9px 11px;font:inherit;outline:none
}
input:focus,select:focus,textarea:focus{border-color:var(--accent)}
textarea{min-height:88px;resize:vertical;line-height:1.45}
input[type=range]{width:100%;accent-color:var(--accent);cursor:pointer;height:6px}
button{
  background:var(--accent);color:#04150e;border:0;border-radius:9px;padding:9px 14px;
  font:inherit;font-weight:600;cursor:pointer;white-space:nowrap;transition:opacity .15s
}
button:hover{opacity:.88}
button.sec{background:#1f283a;color:var(--text);border:1px solid var(--border)}
button.danger{background:var(--danger-bg);color:var(--danger);border:1px solid rgba(248,113,113,.3)}
.chk{display:inline-flex;align-items:center;gap:7px;font-size:13px;color:var(--text);cursor:pointer;user-select:none}
.chk input{width:16px;height:16px;accent-color:var(--accent);margin:0}
.out{margin-top:8px;font-size:13px;color:var(--muted);min-height:18px;word-break:break-word}
pre{
  width:100%;max-width:100%;margin:0;background:#090c11;border:1px solid var(--border);
  border-radius:10px;padding:12px;max-height:260px;overflow-y:auto;overflow-x:hidden;
  font:12px/1.45 ui-monospace,SFMono-Regular,Consolas,monospace;color:#b4c1d8;
  white-space:pre-wrap;word-break:break-word
}
.vol-val{font-size:16px;font-weight:700;color:var(--accent);min-width:48px;text-align:right}
.toast{font-size:12px;color:var(--accent);font-weight:600}
</style>
</head>
<body>
<div class="wrap">
  <div class="topbar">
    <div class="brand">
      <div class="dot"></div>
      <h1>Катя</h1>
      <span class="badge" id="ver">v5.1</span>
    </div>
    <div class="actions">
      <button class="danger" onclick="doStop()">Стоп речь</button>
      <button class="sec" onclick="doClear()">Новый диалог</button>
    </div>
  </div>

  <div class="stats">
    <div class="stat"><div class="stat-k">Эходав VQE AEC</div><div class="stat-v ok" id="sVqe">...</div></div>
    <div class="stat"><div class="stat-k">Микрофон / Гейн</div><div class="stat-v" id="sMic">...</div></div>
    <div class="stat"><div class="stat-k">Алиса</div><div class="stat-v" id="sAlice">...</div></div>
    <div class="stat"><div class="stat-k">MCP Поиск</div><div class="stat-v ok" id="sMcp">...</div></div>
    <div class="stat"><div class="stat-k">Звук с ПК (:17788)</div><div class="stat-v" id="sPc">...</div></div>
    <div class="stat"><div class="stat-k">Свободно RAM / Swap</div><div class="stat-v" id="sRam">...</div></div>
  </div>

  <div class="card">
    <div class="card-h">
      <h2>Громкость (Quasar IPC + LED-кольцо)</h2>
      <span class="vol-val" id="volv">--%</span>
    </div>
    <div class="row">
      <button class="sec" onclick="stepVol(-10)">-10%</button>
      <input type="range" id="vol" min="0" max="100" step="5" style="flex:1" oninput="volv.textContent=this.value+'%'" onchange="setVol(this.value)">
      <button class="sec" onclick="stepVol(10)">+10%</button>
    </div>
  </div>

  <div class="grid2">
    <div class="card">
      <div class="card-h"><h2>Спросить Катю</h2></div>
      <div class="row">
        <input id="ask" placeholder="Например: какая погода завтра?" onkeydown="if(event.key==='Enter')doAsk()">
        <button onclick="doAsk()">Спросить</button>
      </div>
      <div class="out" id="askOut"></div>
    </div>

    <div class="card">
      <div class="card-h">
        <h2>Озвучить текст (TTS)</h2>
        <label class="chk"><input type="checkbox" id="sayWhisp"> Шёпотом</label>
      </div>
      <div class="row">
        <input id="say" placeholder="Любая фраза для колонки..." onkeydown="if(event.key==='Enter')doSay()">
        <button class="sec" onclick="doSay()">Сказать</button>
      </div>
      <div class="out" id="sayOut"></div>
    </div>
  </div>

  <div class="card">
    <div class="card-h">
      <h2>Настройки ассистента</h2>
      <span class="toast" id="cfgMsg"></span>
    </div>
    <div class="grid2" style="margin-bottom:12px">
      <div class="field">
        <label>Голос озвучки</label>
        <select id="voice">
          <option value="shitova.gpu">shitova.gpu — Алиса студийная</option>
          <option value="jane">jane — Джейн</option>
          <option value="omazh">omazh — Омаж</option>
          <option value="oksana">oksana — Оксана</option>
          <option value="zahar">zahar — Захар (мужской)</option>
          <option value="ermil">ermil — Ермил (мужской)</option>
          <option value="kostya">kostya — Костя (мужской)</option>
        </select>
      </div>
      <div class="field">
        <label>Модель OpenCode Go (живой список /v1/models)</label>
        <div class="row">
          <select id="model" style="flex:1"></select>
          <button class="sec" type="button" title="Обновить список моделей" onclick="loadModels(true)">↻</button>
        </div>
      </div>
    </div>
    <div style="margin-bottom:12px">
      <label class="chk"><input type="checkbox" id="whisp"> Авто-шёпот (если шепнуть Кате — она ответит шёпотом)</label>
    </div>
    <div class="field" style="margin-bottom:12px">
      <label>Системный промпт</label>
      <textarea id="prompt"></textarea>
    </div>
    <div class="field" style="margin-bottom:12px">
      <label>MCP-серверы (JSON массив)</label>
      <textarea id="mcp" style="min-height:64px;font-family:ui-monospace,Consolas,monospace;font-size:12px"></textarea>
    </div>
    <button onclick="saveCfg()">Сохранить настройки</button>
  </div>

  <div class="card">
    <div class="card-h">
      <h2>Долговременная память (между перезагрузками)</h2>
      <span class="toast" id="memMsg"></span>
    </div>
    <div class="field" style="margin-bottom:10px">
      <label>По одному факту на строку (также можно говорить: «Катя, запомни...»)</label>
      <textarea id="mem" style="min-height:76px"></textarea>
    </div>
    <button class="sec" onclick="saveMem()">Сохранить память</button>
  </div>

  <div class="card">
    <div class="card-h">
      <h2>Живые логи (/tmp/katya.log)</h2>
      <button class="sec" style="padding:5px 10px;font-size:12px" onclick="refresh()">Обновить</button>
    </div>
    <pre id="logs">Загрузка...</pre>
  </div>
</div>

<script>
const $=id=>document.getElementById(id);
let curVol=50;
async function refresh(){
  try{
    const s=await(await fetch('/api/status')).json();
    curVol=s.volume;
    $('ver').textContent=s.version;
    $('vol').value=s.volume;
    $('volv').textContent=s.volume+'%';
    $('sVqe').textContent=s.vqe_aec?'Активен':'Выкл';
    $('sMic').textContent=s.mic_muted?'МЬЮТ':'RMS '+s.vqe_rms+' ('+s.vqe_gain.toFixed(0)+'x)';
    $('sAlice').textContent=s.alice_state;
    $('sMcp').textContent=s.mcp_tools>0?(s.mcp_tools+' инстр.'):'Выкл';
    $('sPc').textContent=s.pc_audio.active?(s.pc_audio.ducking?'Приглушён':'Играет'):'Ожидание ('+s.pc_audio.packets+')';
    $('sRam').textContent=s.mem_avail_mb+' / '+s.swap_free_mb+' МБ';
    const logs=await(await fetch('/api/logs')).text();
    const el=$('logs');
    const atBottom=(el.scrollHeight-el.scrollTop-el.clientHeight)<40;
    el.textContent=logs;
    if(atBottom)el.scrollTop=el.scrollHeight;
  }catch(e){}
}
async function loadModels(force=false, selected=''){
  const cur=selected||$('model').value||'claude-haiku-5-5';
  const r=await(await fetch('/api/models'+(force?'?refresh=1':''))).json();
  const list=r.models&&r.models.length?r.models:[cur];
  const sel=$('model');
  sel.innerHTML='';
  list.forEach(m=>{
    const o=document.createElement('option');
    o.value=m; o.textContent=m;
    if(m===cur) o.selected=true;
    sel.appendChild(o);
  });
}
async function loadInit(){
  const c=await(await fetch('/api/config')).json();
  $('voice').value=c.voice||'shitova.gpu';
  await loadModels(false, c.opencode_model||'claude-haiku-5-5');
  $('whisp').checked=!!c.auto_whisper;
  $('prompt').value=c.system_prompt||'';
  $('mcp').value=JSON.stringify(c.mcp_servers||[],null,2);
  const m=await(await fetch('/api/memory')).json();
  $('mem').value=(m.facts||[]).join('\n');
  refresh();
}
async function setVol(v){
  v=Math.max(0,Math.min(100,Number(v)));
  curVol=v; $('vol').value=v; $('volv').textContent=v+'%';
  await fetch('/api/volume',{method:'POST',body:JSON.stringify({percent:v})});
}
function stepVol(d){setVol(curVol+d);}
async function doStop(){await fetch('/api/stop',{method:'POST'});}
async function doClear(){await fetch('/api/clear',{method:'POST'});$('askOut').textContent='Контекст диалога очищен.';}
async function doAsk(){
  const q=$('ask').value.trim(); if(!q)return;
  $('askOut').textContent='Думаю и озвучиваю...';
  const r=await(await fetch('/api/ask',{method:'POST',body:JSON.stringify({query:q})})).json();
  $('askOut').textContent=r.reply||r.error||'Готово';
  $('ask').value='';
}
async function doSay(){
  const t=$('say').value.trim(); if(!t)return;
  $('sayOut').textContent='Озвучиваю...';
  const r=await(await fetch('/api/say',{method:'POST',body:JSON.stringify({text:t,whisper:$('sayWhisp').checked})})).json();
  $('sayOut').textContent=r.error||'Сказано!';
  $('say').value='';
}
async function saveCfg(){
  let mcp=[];
  try{mcp=JSON.parse($('mcp').value||'[]')}catch(e){alert('Ошибка JSON в поле MCP-серверов');return;}
  await fetch('/api/config',{method:'POST',body:JSON.stringify({
    voice:$('voice').value,opencode_model:$('model').value,
    auto_whisper:$('whisp').checked,system_prompt:$('prompt').value,mcp_servers:mcp
  })});
  $('cfgMsg').textContent='Сохранено!';
  setTimeout(()=>$('cfgMsg').textContent='',2500);
}
async function saveMem(){
  const facts=$('mem').value.split('\n').map(s=>s.trim()).filter(Boolean);
  await fetch('/api/memory',{method:'POST',body:JSON.stringify({facts})});
  $('memMsg').textContent='Память обновлена!';
  setTimeout(()=>$('memMsg').textContent='',2500);
}
loadInit();
setInterval(refresh,2500);
</script>
</body>
</html>`
