package main

import (
	"bufio"
	"context"
	"crypto/rand"
	"crypto/tls"
	"crypto/x509"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"flag"
	"io"
	"log"
	"math"
	"net/http"
	"os"
	"os/exec"
	"strings"
	"sync"
	"sync/atomic"
	"time"
)

type Config struct {
	OpenCodeURL     string            `json:"opencode_url"`
	OpenCodeKey     string            `json:"opencode_key"`
	OpenCodeModel   string            `json:"opencode_model"`
	OpenCodeSession string            `json:"opencode_session"`
	Voice           string            `json:"voice"`
	SystemPrompt    string            `json:"system_prompt"`
	KWSBin          string            `json:"kws_bin"`
	KWSDir          string            `json:"kws_dir"`
	LoopPlayDev     string            `json:"loop_play_dev"`
	LoopCapDev      string            `json:"loop_cap_dev"`
	SpkDev          string            `json:"spk_dev"`
	CAFile          string            `json:"ca_file"`
	VQEGain         float64           `json:"vqe_gain"`
	AutoWhisper     bool              `json:"auto_whisper"`
	WebAddr         string            `json:"web_addr"`
	PCAudioPort     int               `json:"pc_audio_port"`
	MemoryFile      string            `json:"memory_file"`
	MCPServers      []MCPServerConfig `json:"mcp_servers"`
}

func loadConfig(path string) Config {
	cfg := Config{
		OpenCodeURL:     "https://opencode.ai/zen/go/v1/chat/completions",
		OpenCodeModel:   "claude-haiku-5-5",
		OpenCodeSession: "katya-station-01",
		Voice:           "shitova.gpu",
		KWSBin:          "/bkupgrade/katya/sherpa/bin/sherpa-onnx-keyword-spotter-alsa",
		KWSDir:          "/bkupgrade/katya/kws",
		LoopPlayDev:     "plughw:1,0,0",
		LoopCapDev:      "plughw:1,1,0",
		SpkDev:          "soft_volume",
		CAFile:          "/system/vendor/quasar/ca-certificates.crt",
		VQEGain:         28.0,
		AutoWhisper:     true,
		WebAddr:         ":8088",
		PCAudioPort:     17788,
		MemoryFile:      "/bkupgrade/katya/memory.json",
	}
	if b, err := os.ReadFile(path); err == nil {
		_ = json.Unmarshal(b, &cfg)
	}
	if cfg.VQEGain <= 0 {
		cfg.VQEGain = 28.0
	}
	if cfg.WebAddr == "" {
		cfg.WebAddr = ":8088"
	}
	if cfg.PCAudioPort <= 0 {
		cfg.PCAudioPort = 17788
	}
	if cfg.MemoryFile == "" {
		cfg.MemoryFile = "/bkupgrade/katya/memory.json"
	}
	return cfg
}

func randomHex16() string {
	b := make([]byte, 16)
	_, _ = rand.Read(b)
	return hex.EncodeToString(b)
}

func makeTLSConfig(caFile string) *tls.Config {
	pool, err := x509.SystemCertPool()
	if err != nil || pool == nil {
		pool = x509.NewCertPool()
	}
	if caFile != "" {
		if pem, err := os.ReadFile(caFile); err == nil {
			pool.AppendCertsFromPEM(pem)
		}
	}
	return &tls.Config{RootCAs: pool, MinVersion: tls.VersionTLS12}
}

// --- AudioStreamHub: buffers post-AEC 16kHz PCM pre-roll & live stream for Yandex ASR ---
type AudioStreamHub struct {
	mu     sync.Mutex
	ring   [][]byte
	liveCh chan []byte
}

func newAudioStreamHub() *AudioStreamHub {
	return &AudioStreamHub{ring: make([][]byte, 0, 40)}
}

func (h *AudioStreamHub) Feed(chunk []byte) {
	cp := make([]byte, len(chunk))
	copy(cp, chunk)
	h.mu.Lock()
	if len(h.ring) >= 25 { // ~0.5s pre-roll
		h.ring = h.ring[1:]
	}
	h.ring = append(h.ring, cp)
	if h.liveCh != nil {
		select {
		case h.liveCh <- cp:
		default:
		}
	}
	h.mu.Unlock()
}

func (h *AudioStreamHub) StartCapture(includePreRoll bool) ([]byte, <-chan []byte, func()) {
	ch := make(chan []byte, 256)
	var pre []byte
	h.mu.Lock()
	if includePreRoll {
		for _, c := range h.ring {
			pre = append(pre, c...)
		}
	}
	h.liveCh = ch
	h.mu.Unlock()
	stop := func() {
		h.mu.Lock()
		if h.liveCh == ch {
			h.liveCh = nil
		}
		h.mu.Unlock()
	}
	return pre, ch, stop
}

// startVQELoopFeeder reads post-AEC + post-NS 16kHz mono audio directly from maind's yio_audio:9850 ("vqe_0")
// and feeds BOTH AudioStreamHub (Yandex ASR) and snd-aloop (Sherpa-ONNX KWS) with zero asound.conf hacks!
func startVQELoopFeeder(quasar *QuasarIPC, loopPlayDev string, gain float64, hub *AudioStreamHub) {
	loopCh := make(chan []byte, 32)

	// Writer goroutine to snd-aloop (never blocks VQE TCP reader)
	go func() {
		for {
			cmd := exec.Command("aplay", "-q", "-D", loopPlayDev, "-f", "S16_LE", "-r", "16000", "-c", "1",
				"--period-time=20000", "--buffer-time=80000")
			stdin, err := cmd.StdinPipe()
			if err != nil {
				time.Sleep(time.Second)
				continue
			}
			if err := cmd.Start(); err != nil {
				log.Printf("[vqe-feeder] aplay start err: %v", err)
				time.Sleep(2 * time.Second)
				continue
			}
			log.Printf("[vqe-feeder] yio_audio vqe_0 (AEC) -> ALSA %s", loopPlayDev)
			for chunk := range loopCh {
				if _, werr := stdin.Write(chunk); werr != nil {
					break
				}
			}
			_ = stdin.Close()
			_ = cmd.Wait()
			time.Sleep(500 * time.Millisecond)
		}
	}()

	// Post-AEC TCP stream reader
	go quasar.StreamVQEAudio(context.Background(), gain, func(pcm []byte) {
		hub.Feed(pcm)
		cp := make([]byte, len(pcm))
		copy(cp, pcm)
		select {
		case loopCh <- cp:
		default:
		}
	})
}

func playWakeChime(spkDev string) {
	cmd := exec.Command("aplay", "-q", "-D", spkDev, "-f", "S16_LE", "-r", "16000", "-c", "1")
	stdin, err := cmd.StdinPipe()
	if err != nil {
		return
	}
	if err := cmd.Start(); err != nil {
		return
	}
	total := 1200 + 1760
	buf := make([]byte, total*2)
	for i := 0; i < total; i++ {
		var freq float64
		var env float64
		if i < 1200 {
			freq = 587.33
			t := float64(i) / 1200.0
			env = math.Sin(math.Pi * t)
		} else {
			freq = 880.0
			t := float64(i-1200) / 1760.0
			env = math.Sin(math.Pi * t)
		}
		v := int16(4200.0 * env * math.Sin(2.0*math.Pi*freq*float64(i)/16000.0))
		binary.LittleEndian.PutUint16(buf[i*2:i*2+2], uint16(v))
	}
	_, _ = stdin.Write(buf)
	_ = stdin.Close()
	_ = cmd.Wait()
}

func cleanForSpeech(s string) string {
	s = strings.NewReplacer("*", "", "#", "", "`", "", "\n", " ", "—", ", ").Replace(s)
	return strings.TrimSpace(s)
}

func stripWakeWord(text string) string {
	words := strings.Fields(text)
	kept := make([]string, 0, len(words))
	for _, w := range words {
		low := strings.Trim(strings.ToLower(w), ",.!?:;-—\"'()«»")
		if low == "катя" || low == "катю" || low == "кать" ||
			strings.HasPrefix(low, "катюш") || strings.HasPrefix(low, "катеньк") {
			continue
		}
		kept = append(kept, w)
	}
	res := strings.Join(kept, " ")
	return strings.TrimLeft(res, ",.!?:;-— ")
}

func isAliceCommand(raw string) bool {
	low := strings.TrimLeft(strings.ToLower(strings.TrimSpace(raw)), ",.!?:;-— ")
	return strings.HasPrefix(low, "алиса") || strings.HasPrefix(low, "яндекс")
}

func isDialogEndPhrase(q string) bool {
	low := strings.Trim(strings.ToLower(strings.TrimSpace(q)), ".!?, ")
	switch low {
	case "отбой", "всё", "все", "ничего", "пока", "до свидания", "спасибо пока", "всё спасибо", "все спасибо", "нет спасибо":
		return true
	}
	return false
}

func main() {
	testAsk := flag.String("test-ask", "", "Test OpenCode + Tools + anonymous Yandex HD TTS and exit")
	testVQE := flag.Bool("test-vqe", false, "Test live yio_audio:9850 vqe_0 AEC stream + Quasar IPC and exit")
	cfgPath := flag.String("config", "/bkupgrade/katya/config.json", "Path to config.json")
	flag.Parse()

	cfg := loadConfig(*cfgPath)
	var cfgMu sync.RWMutex
	getCfg := func() Config {
		cfgMu.RLock()
		c := cfg
		cfgMu.RUnlock()
		return c
	}
	setVoice := func(v string) {
		cfgMu.Lock()
		cfg.Voice = v
		b, _ := json.MarshalIndent(cfg, "", "  ")
		_ = os.WriteFile(*cfgPath+".tmp", b, 0644)
		_ = os.Rename(*cfgPath+".tmp", *cfgPath)
		cfgMu.Unlock()
		log.Printf("[VOICE] Switched to %s", v)
	}

	tlsCfg := makeTLSConfig(cfg.CAFile)
	httpClient := &http.Client{
		Timeout:   30 * time.Second,
		Transport: &http.Transport{TLSClientConfig: tlsCfg},
	}
	var stopKatyaNow func(reason string)
	quasar := newQuasarIPC(func(phrase string) {
		if stopKatyaNow != nil {
			stopKatyaNow("CommandSpotter:" + phrase)
		}
	})
	mem := newMemoryStore(cfg.MemoryFile)
	mcp := newMCPManager(httpClient, cfg.MCPServers)

	if *testVQE {
		time.Sleep(500 * time.Millisecond)
		log.Printf("[TEST-IPC] AliceState=%s, NativeVolume=%d%%, MicMuted=%v",
			quasar.AliceStateName(), quasar.GetVolume(), quasar.IsMicMuted())
		ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
		defer cancel()
		frames := 0
		var maxPeak int16
		quasar.StreamVQEAudio(ctx, cfg.VQEGain, func(pcm []byte) {
			frames++
			for i := 0; i+1 < len(pcm); i += 2 {
				s := int16(binary.LittleEndian.Uint16(pcm[i:]))
				if s < 0 {
					s = -s
				}
				if s > maxPeak {
					maxPeak = s
				}
			}
		})
		log.Printf("[TEST-VQE] Received %d vqe_0 frames in 2s (peak=%d, gain=%.1fx)", frames, maxPeak, cfg.VQEGain)
		return
	}

	if *testAsk != "" {
		t0 := time.Now()
		c := getCfg()
		log.Printf("[TEST] Katya v5 test (%s, voice=%s@48kHz, vol=%d%%): %q", c.OpenCodeModel, c.Voice, quasar.GetVolume(), *testAsk)
		ctx := context.Background()
		spk := newSeamlessSpeaker(tlsCfg, c, nil, false, func() {
			log.Printf("[TEST +%.2fs] First audio chunk playing!", time.Since(t0).Seconds())
		})
		reply, err := askOpenCodeWithTools(ctx, httpClient, mcp, quasar, mem, c, setVoice, []map[string]any{
			{"role": "system", "content": c.SystemPrompt + mem.PromptSuffix()},
			{"role": "user", "content": *testAsk},
		}, func(sent string) {
			log.Printf("[TEST +%.2fs] Speaking: %s", time.Since(t0).Seconds(), sent)
			if err := spk.Speak(ctx, sent); err != nil {
				log.Printf("[TEST] TTS err: %v", err)
			}
		}, nil)
		spk.Close()
		if err != nil {
			log.Fatalf("[TEST] OpenCode err: %v", err)
		}
		log.Printf("[TEST +%.2fs] Done! Full reply: %s", time.Since(t0).Seconds(), reply)
		return
	}

	log.Printf("Katya v5 starting (arch=arm64, model=%s, voice=%s@48kHz, vqe_aec=9850, aliced=9875, vol=9910/9921, whisper=%v, web=%s, pc_audio=:%d)",
		cfg.OpenCodeModel, cfg.Voice, cfg.AutoWhisper, cfg.WebAddr, cfg.PCAudioPort)

	var katyaBusy atomic.Bool
	led := newLEDController(quasar.AliceIsActive)
	hub := newAudioStreamHub()
	startVQELoopFeeder(quasar, cfg.LoopPlayDev, cfg.VQEGain, hub)

	pcAudio := newPCAudioReceiver(cfg.PCAudioPort, cfg.SpkDev, func() bool {
		return katyaBusy.Load() || quasar.AliceIsActive()
	})

	var (
		mu                sync.Mutex
		inSession         bool
		speaking          bool
		speakStart        time.Time
		selfWakeMuteUntil time.Time
		lastWakeTime      time.Time
		sessionCancel     context.CancelFunc
		sessionDone       chan struct{}
		activeSpk         *SeamlessSpeaker
		bargeInWaiting    bool
		history           []map[string]any
	)

	stopKatyaNow = func(reason string) {
		mu.Lock()
		if !inSession {
			mu.Unlock()
			return
		}
		log.Printf("[STOP] Interrupting Katya immediately (%s)", reason)
		c := sessionCancel
		s := activeSpk
		mu.Unlock()
		if c != nil {
			c()
		}
		if s != nil {
			s.Cancel()
		}
		led.Set(LEDOff)
	}

	buildMessages := func(userMsg string) []map[string]any {
		c := getCfg()
		sysPrompt := c.SystemPrompt + mem.PromptSuffix()
		mu.Lock()
		history = append(history, map[string]any{"role": "user", "content": userMsg})
		if len(history) > 14 {
			history = history[len(history)-14:]
		}
		out := make([]map[string]any, 0, len(history)+1)
		out = append(out, map[string]any{"role": "system", "content": sysPrompt})
		out = append(out, history...)
		mu.Unlock()
		return out
	}

	announceTimer := func(msg string) {
		log.Printf("[TIMER] %s", msg)
		c := getCfg()
		katyaBusy.Store(true)
		led.Set(LEDSpeaking)
		playWakeChime(c.SpkDev)
		spk := newSeamlessSpeaker(tlsCfg, c, nil, false, nil)
		_ = spk.Speak(context.Background(), msg)
		spk.Close()
		led.Set(LEDOff)
		katyaBusy.Store(false)
	}

	// Start embedded Web Control Panel on :8088
	startWebPanel(&WebPanel{
		addr:       cfg.WebAddr,
		cfgPath:    *cfgPath,
		cfgMu:      &cfgMu,
		cfg:        &cfg,
		httpClient: httpClient,
		quasar:     quasar,
		mem:     mem,
		pcAudio: pcAudio,
		mcp:     mcp,
		askAndSpeak: func(query string) (string, error) {
			c := getCfg()
			katyaBusy.Store(true)
			led.Set(LEDThinking)
			defer func() {
				led.Set(LEDOff)
				katyaBusy.Store(false)
			}()
			ctx := context.Background()
			spk := newSeamlessSpeaker(tlsCfg, c, nil, false, func() { led.Set(LEDSpeaking) })
			msgs := buildMessages(query)
			reply, err := askOpenCodeWithTools(ctx, httpClient, mcp, quasar, mem, c, setVoice, msgs, func(sent string) {
				_ = spk.Speak(ctx, sent)
			}, announceTimer)
			spk.Close()
			if err == nil && reply != "" {
				mu.Lock()
				history = append(history, map[string]any{"role": "assistant", "content": reply})
				mu.Unlock()
			}
			return reply, err
		},
		sayText: func(text string) error {
			c := getCfg()
			katyaBusy.Store(true)
			led.Set(LEDSpeaking)
			defer func() {
				led.Set(LEDOff)
				katyaBusy.Store(false)
			}()
			spk := newSeamlessSpeaker(tlsCfg, c, nil, false, nil)
			err := spk.Speak(context.Background(), text)
			spk.Close()
			return err
		},
		stopSpeaking: func() {
			stopKatyaNow("WebUI")
		},
		clearHistory: func() {
			mu.Lock()
			history = nil
			mu.Unlock()
		},
	})

	var startSession func(ctx context.Context, cancel context.CancelFunc, done chan struct{}, isBargeIn bool)
	startSession = func(ctx context.Context, cancel context.CancelFunc, done chan struct{}, isBargeIn bool) {
		katyaBusy.Store(true)
		defer func() {
			cancel()
			led.Set(LEDOff)
			katyaBusy.Store(false)
			mu.Lock()
			inSession = false
			speaking = false
			activeSpk = nil
			sessionCancel = nil
			mu.Unlock()
			close(done)
		}()

		for turn := 0; turn < 6; turn++ {
			if ctx.Err() != nil || quasar.IsMicMuted() {
				return
			}
			// If native Alice took over between turns, yield gracefully!
			if turn > 0 && quasar.AliceIsActive() {
				log.Printf("[KATYA] Native Alice active (%s), yielding follow-up.", quasar.AliceStateName())
				return
			}

			c := getCfg()
			t0 := time.Now()
			led.Set(LEDListening)

			var (
				preRoll     []byte
				liveCh      <-chan []byte
				stopCap     func()
				initialWait time.Duration
			)
			if turn == 0 {
				playWakeChime(c.SpkDev)
				preRoll, liveCh, stopCap = hub.StartCapture(!isBargeIn)
				initialWait = 6 * time.Second
			} else {
				select {
				case <-ctx.Done():
					return
				case <-time.After(220 * time.Millisecond):
				}
				log.Printf("[KATYA] Follow-up mode (turn %d, waiting 5s)...", turn+1)
				preRoll, liveCh, stopCap = hub.StartCapture(false)
				initialWait = 5 * time.Second
			}

			rawText, capPCM, reuseConn, err := yandexASRStream(ctx, tlsCfg, preRoll, liveCh, initialWait)
			stopCap()
			if err != nil {
				if ctx.Err() == nil {
					log.Printf("[KATYA] Yandex ASR error: %v", err)
				}
				return
			}

			rawText = strings.TrimSpace(rawText)
			if rawText == "" {
				if reuseConn != nil {
					reuseConn.Close()
				}
				if turn > 0 {
					log.Printf("[KATYA] Follow-up timeout (5s silence), ending dialog.")
				}
				return
			}

			if isAliceCommand(rawText) {
				log.Printf("[KATYA] Alice command detected (%q), yielding silently!", rawText)
				if reuseConn != nil {
					reuseConn.Close()
				}
				return
			}

			q := stripWakeWord(rawText)
			log.Printf("[YA-ASR %.2fs] turn=%d raw=%q -> q=%q", time.Since(t0).Seconds(), turn+1, rawText, q)

			// User said just "Катя" and paused -> keep listening 5s for the actual question!
			if turn == 0 && len([]rune(q)) < 2 && strings.Contains(strings.ToLower(rawText), "кат") {
				if reuseConn != nil {
					reuseConn.Close()
				}
				log.Printf("[KATYA] Wake-only heard, listening 5s for question...")
				_, liveCh2, stopCap2 := hub.StartCapture(false)
				raw2, capPCM2, reuseConn2, err2 := yandexASRStream(ctx, tlsCfg, nil, liveCh2, 5*time.Second)
				stopCap2()
				if err2 != nil || strings.TrimSpace(raw2) == "" {
					if reuseConn2 != nil {
						reuseConn2.Close()
					}
					return
				}
				if isAliceCommand(raw2) {
					if reuseConn2 != nil {
						reuseConn2.Close()
					}
					return
				}
				reuseConn = reuseConn2
				capPCM = capPCM2
				q = stripWakeWord(raw2)
				log.Printf("[YA-ASR follow %.2fs] raw=%q -> q=%q", time.Since(t0).Seconds(), raw2, q)
			}

			if len([]rune(q)) < 2 {
				if reuseConn != nil {
					reuseConn.Close()
				}
				return
			}

			if turn > 0 && isDialogEndPhrase(q) {
				if reuseConn != nil {
					reuseConn.Close()
				}
				log.Printf("[KATYA] Dialog ended by user (%q).", q)
				return
			}

			if tryLocalCommand(q, quasar) {
				if reuseConn != nil {
					reuseConn.Close()
				}
				playWakeChime(c.SpkDev)
				return
			}

			// Confirmed Katya query -> cancel any accidental native Alice dialog instantly via TCP 9875
			quasar.CancelAlice()

			// Auto-whisper acoustic detection
			replyWhisper := false
			if c.AutoWhisper && len(capPCM) > 0 {
				w, zcr, corr, vf := detectWhisper(capPCM)
				if w {
					replyWhisper = true
					log.Printf("[WHISPER] Detected whisper! (zcr=%.2f corr=%.2f voiced=%.2f) -> replying in whisper", zcr, corr, vf)
				}
			}

			led.Set(LEDThinking)
			msgs := buildMessages(q)

			tAsk := time.Now()
			spk := newSeamlessSpeaker(tlsCfg, c, reuseConn, replyWhisper, func() {
				mu.Lock()
				speaking = true
				speakStart = time.Now()
				mu.Unlock()
				led.Set(LEDSpeaking)
			})
			mu.Lock()
			activeSpk = spk
			mu.Unlock()

			sentCh := make(chan string, 16)
			ttsDone := make(chan struct{})
			go func() {
				defer close(ttsDone)
				for sent := range sentCh {
					if ctx.Err() != nil {
						continue
					}
					// Refresh voice in case set_voice tool just switched it!
					spk.cfg.Voice = getCfg().Voice
					// Prevent self-barge-in if Katya speaks her own name ("Катя" / "Катю...")
					lowSent := strings.ToLower(sent)
					if strings.Contains(lowSent, "катя") || strings.Contains(lowSent, "катю") || strings.Contains(lowSent, "кате") {
						mu.Lock()
						selfWakeMuteUntil = time.Now().Add(5 * time.Second)
						mu.Unlock()
					}
					log.Printf("[TTS +%.2fs] %s", time.Since(tAsk).Seconds(), sent)
					if err := spk.Speak(ctx, sent); err != nil && ctx.Err() == nil {
						log.Printf("[TTS] error: %v", err)
					}
				}
				spk.Close()
			}()

			reply, err := askOpenCodeWithTools(ctx, httpClient, mcp, quasar, mem, c, setVoice, msgs, func(sent string) {
				select {
				case sentCh <- sent:
				case <-ctx.Done():
				}
			}, announceTimer)
			if err != nil {
				if ctx.Err() == nil {
					log.Printf("[KATYA] OpenCode error: %v", err)
					sentCh <- "Ой, не смогла достучаться до сервера."
				}
			} else if reply != "" {
				mu.Lock()
				history = append(history, map[string]any{"role": "assistant", "content": reply})
				mu.Unlock()
			}
			close(sentCh)
			<-ttsDone

			mu.Lock()
			speaking = false
			activeSpk = nil
			mu.Unlock()

			if ctx.Err() != nil {
				log.Printf("[KATYA] Turn interrupted (barge-in) at %.2fs", time.Since(tAsk).Seconds())
				return
			}
			log.Printf("[KATYA] Turn %d complete in %.2fs -> entering 5s follow-up", turn+1, time.Since(tAsk).Seconds())
		}
	}

	triggerWake := func() {
		if quasar.IsMicMuted() {
			log.Printf("[WAKE] Ignored because mic is muted.")
			return
		}
		if quasar.AliceIsActive() {
			log.Printf("[WAKE] Ignored because Alice is active (%s).", quasar.AliceStateName())
			return
		}

		mu.Lock()
		now := time.Now()
		if now.Sub(lastWakeTime) < 650*time.Millisecond {
			mu.Unlock()
			return
		}
		lastWakeTime = now

		if !inSession {
			inSession = true
			ctx, cancel := context.WithCancel(context.Background())
			done := make(chan struct{})
			sessionCancel = cancel
			sessionDone = done
			mu.Unlock()
			go startSession(ctx, cancel, done, false)
			return
		}

		// True full-duplex post-AEC barge-in while Katya is speaking!
		if speaking && time.Since(speakStart) > 500*time.Millisecond && !bargeInWaiting {
			if time.Now().Before(selfWakeMuteUntil) {
				mu.Unlock()
				log.Printf("[WAKE] Ignored self-name echo while speaking own name.")
				return
			}
			log.Printf("[BARGE-IN] User interrupted Katya! Cleanly stopping TTS (SIGINT).")
			bargeInWaiting = true
			oldCancel := sessionCancel
			oldSpk := activeSpk
			oldDone := sessionDone
			mu.Unlock()

			if oldCancel != nil {
				oldCancel()
			}
			if oldSpk != nil {
				oldSpk.Cancel()
			}
			go func() {
				if oldDone != nil {
					<-oldDone
				}
				mu.Lock()
				bargeInWaiting = false
				if inSession {
					mu.Unlock()
					return
				}
				inSession = true
				ctx, cancel := context.WithCancel(context.Background())
				done := make(chan struct{})
				sessionCancel = cancel
				sessionDone = done
				mu.Unlock()
				startSession(ctx, cancel, done, true)
			}()
			return
		}
		mu.Unlock()
	}

	// Main loop: Russian KWS spotter watching for "катя" / "стоп" / "хватит" on post-AEC loopback audio!
	// Use --num-threads=1 + OMP_WAIT_POLICY=PASSIVE to stop ONNX OpenMP busy-spinning (cuts CPU from 49% -> ~15% so loopback never drops frames during music!)
	for {
		c := getCfg()
		args := []string{
			"--tokens=" + c.KWSDir + "/tokens.txt",
			"--encoder=" + c.KWSDir + "/encoder.int8.onnx",
			"--decoder=" + c.KWSDir + "/decoder.onnx",
			"--joiner=" + c.KWSDir + "/joiner.int8.onnx",
			"--keywords-file=" + c.KWSDir + "/katya_keywords.txt",
			"--num-threads=1",
			c.LoopCapDev,
		}
		cmd := exec.Command(c.KWSBin, args...)
		cmd.Env = append(os.Environ(),
			"LD_LIBRARY_PATH=/bkupgrade/katya/sherpa/lib:/usr/lib:/lib",
			"OMP_WAIT_POLICY=PASSIVE",
			"OMP_NUM_THREADS=1",
		)
		pr, pw := io.Pipe()
		cmd.Stdout = pw
		cmd.Stderr = pw
		if err := cmd.Start(); err != nil {
			_ = pw.Close()
			_ = pr.Close()
			log.Printf("[kws] start err: %v", err)
			time.Sleep(3 * time.Second)
			continue
		}
		go func() {
			_ = cmd.Wait()
			_ = pw.Close()
		}()

		log.Printf("[kws] Russian KWS spotter listening on post-AEC %s...", c.LoopCapDev)
		sc := bufio.NewScanner(pr)
		for sc.Scan() {
			line := strings.TrimSpace(sc.Text())
			if line == "" {
				continue
			}
			if strings.Contains(line, "Started") || strings.Contains(line, "Error") || strings.Contains(line, "error") {
				log.Printf("[kws-msg] %s", line)
			}
			lowLine := strings.ToLower(line)
			if strings.Contains(lowLine, "keywords_file") {
				continue
			}
			if strings.Contains(lowLine, "стоп") || strings.Contains(lowLine, "хватит") {
				stopKatyaNow("KWS:" + line)
				continue
			}
			if strings.Contains(lowLine, "катя") {
				log.Printf("[WAKE] KWS triggered: %s", line)
				triggerWake()
			}
		}
		_ = pr.Close()
		led.Set(LEDOff)
		log.Printf("[kws] exited, restarting in 2s...")
		time.Sleep(2 * time.Second)
	}
}
