package main

import (
	"bufio"
	"bytes"
	"context"
	"crypto/tls"
	"encoding/binary"
	"encoding/json"
	"fmt"
	"io"
	"log"
	"net/http"
	"os/exec"
	"strings"
	"sync"
	"syscall"
	"time"

	"github.com/gorilla/websocket"
)

const (
	yandexUniproxyURL = "wss://uniproxy.alice.yandex.net/uni.ws"
	yandexAuthToken   = "51ae06cc-5c8f-48dc-93ae-7214517679e6"
)

// dialYandexUniproxy connects 100% anonymously: fresh random UUID per connection, NO oauth_token, NO personal device ID.
func dialYandexUniproxy(tlsCfg *tls.Config) (*websocket.Conn, error) {
	dialer := websocket.Dialer{
		TLSClientConfig:  tlsCfg,
		HandshakeTimeout: 8 * time.Second,
	}
	conn, _, err := dialer.Dial(yandexUniproxyURL, nil)
	if err != nil {
		return nil, err
	}
	syncMsg := map[string]any{
		"event": map[string]any{
			"header": map[string]any{
				"namespace": "System",
				"name":      "SynchronizeState",
				"messageId": randomHex16(),
			},
			"payload": map[string]any{
				"auth_token": yandexAuthToken,
				"uuid":       randomHex16(),
			},
		},
	}
	if err := conn.WriteJSON(syncMsg); err != nil {
		conn.Close()
		return nil, err
	}
	return conn, nil
}

// yandexASRStream streams live 16kHz post-AEC PCM on an anonymous Yandex Uniproxy WS,
// returning (transcript, capturedPCMForWhisper, reusableConn, err).
func yandexASRStream(ctx context.Context, tlsCfg *tls.Config, preRoll []byte, liveCh <-chan []byte, initialWait time.Duration) (string, []byte, *websocket.Conn, error) {
	if initialWait <= 0 {
		initialWait = 6 * time.Second
	}
	conn, err := dialYandexUniproxy(tlsCfg)
	if err != nil {
		return "", nil, nil, fmt.Errorf("uniproxy dial: %w", err)
	}

	const streamID uint32 = 1
	recEvent := map[string]any{
		"event": map[string]any{
			"header": map[string]any{
				"namespace": "ASR",
				"name":      "Recognize",
				"messageId": randomHex16(),
				"streamId":  streamID,
			},
			"payload": map[string]any{
				"lang":        "ru-RU",
				"topic":       "quasar-general",
				"format":      "audio/x-pcm;bit=16;rate=16000",
				"punctuation": true,
				"advancedASROptions": map[string]any{
					"partial_results": true,
				},
			},
		},
	}
	if err := conn.WriteJSON(recEvent); err != nil {
		conn.Close()
		return "", nil, nil, err
	}

	var (
		writeMu   sync.Mutex
		stateMu   sync.Mutex
		resultCh  = make(chan string, 1)
		errCh     = make(chan error, 1)
		lastText  string
		heardAny  bool
		lastChg   = time.Now()
		startTime = time.Now()
		captured  bytes.Buffer
	)
	const maxWhisperCap = 16000 * 2 * 6 // up to 6s of 16kHz PCM for acoustic whisper check

	sendPCM := func(pcm []byte) error {
		if len(pcm) == 0 {
			return nil
		}
		if captured.Len() < maxWhisperCap {
			rem := maxWhisperCap - captured.Len()
			if len(pcm) <= rem {
				captured.Write(pcm)
			} else {
				captured.Write(pcm[:rem])
			}
		}
		frame := make([]byte, 4+len(pcm))
		binary.BigEndian.PutUint32(frame[:4], streamID)
		copy(frame[4:], pcm)
		writeMu.Lock()
		err := conn.WriteMessage(websocket.BinaryMessage, frame)
		writeMu.Unlock()
		return err
	}

	go func() {
		for {
			_ = conn.SetReadDeadline(time.Now().Add(25 * time.Second))
			mt, data, err := conn.ReadMessage()
			if err != nil {
				errCh <- err
				return
			}
			if mt != websocket.TextMessage {
				continue
			}
			var msg struct {
				Directive struct {
					Header struct {
						Namespace string `json:"namespace"`
						Name      string `json:"name"`
					} `json:"header"`
					Payload struct {
						EndOfUtt    bool `json:"endOfUtt"`
						Recognition []struct {
							Normalized string `json:"normalized"`
						} `json:"recognition"`
					} `json:"payload"`
				} `json:"directive"`
			}
			if err := json.Unmarshal(data, &msg); err != nil {
				continue
			}
			if msg.Directive.Header.Namespace == "ASR" && msg.Directive.Header.Name == "Result" {
				txt := ""
				if len(msg.Directive.Payload.Recognition) > 0 {
					txt = strings.TrimSpace(msg.Directive.Payload.Recognition[0].Normalized)
				}
				stateMu.Lock()
				if txt != "" && txt != lastText {
					lastText = txt
					heardAny = true
					lastChg = time.Now()
					log.Printf("[YA-ASR partial] %s", txt)
				}
				curTxt := lastText
				stateMu.Unlock()
				if msg.Directive.Payload.EndOfUtt {
					resultCh <- curTxt
					return
				}
			}
		}
	}()

	for off := 0; off < len(preRoll); off += 3200 {
		end := off + 3200
		if end > len(preRoll) {
			end = len(preRoll)
		}
		if err := sendPCM(preRoll[off:end]); err != nil {
			conn.Close()
			return "", nil, nil, err
		}
	}

	var batch bytes.Buffer
	ticker := time.NewTicker(80 * time.Millisecond)
	defer ticker.Stop()

	closeStream := func() {
		sc := map[string]any{
			"streamcontrol": map[string]any{
				"streamId":  streamID,
				"messageId": randomHex16(),
				"action":    0,
				"reason":    0,
			},
		}
		writeMu.Lock()
		_ = conn.WriteJSON(sc)
		writeMu.Unlock()
	}

	for {
		select {
		case res := <-resultCh:
			closeStream()
			return res, captured.Bytes(), conn, nil
		case err := <-errCh:
			conn.Close()
			stateMu.Lock()
			lt := lastText
			stateMu.Unlock()
			if lt != "" {
				return lt, captured.Bytes(), nil, nil
			}
			return "", nil, nil, err
		case <-ctx.Done():
			closeStream()
			conn.Close()
			stateMu.Lock()
			lt := lastText
			stateMu.Unlock()
			return lt, captured.Bytes(), nil, ctx.Err()
		case chunk := <-liveCh:
			batch.Write(chunk)
			if batch.Len() >= 2560 { // 80ms
				if err := sendPCM(batch.Bytes()); err != nil {
					conn.Close()
					stateMu.Lock()
					lt := lastText
					stateMu.Unlock()
					return lt, captured.Bytes(), nil, err
				}
				batch.Reset()
			}
		case <-ticker.C:
			if batch.Len() > 0 {
				_ = sendPCM(batch.Bytes())
				batch.Reset()
			}
			stateMu.Lock()
			ha := heardAny
			lc := lastChg
			lt := lastText
			stateMu.Unlock()

			if !ha && time.Since(startTime) > initialWait {
				closeStream()
				conn.Close()
				return "", nil, nil, nil
			}
			if ha && time.Since(lc) > 2000*time.Millisecond {
				closeStream()
				select {
				case res := <-resultCh:
					return res, captured.Bytes(), conn, nil
				case <-time.After(800 * time.Millisecond):
					conn.Close()
					return lt, captured.Bytes(), nil, nil
				}
			}
			if time.Since(startTime) > 25*time.Second {
				closeStream()
				conn.Close()
				return lt, captured.Bytes(), nil, nil
			}
		}
	}
}

// SeamlessSpeaker keeps ONE aplay process open across all sentences of a reply (zero clicks/gaps!),
// reuses the open anonymous Yandex Uniproxy WebSocket, supports whisper mode, and NEVER sends SIGKILL to aplay on dmix!
type SeamlessSpeaker struct {
	mu       sync.Mutex
	tlsCfg   *tls.Config
	cfg      Config
	conn     *websocket.Conn
	cmd      *exec.Cmd
	stdin    io.WriteCloser
	started  bool
	canceled bool
	whisper  bool
	onStart  func()
}

func newSeamlessSpeaker(tlsCfg *tls.Config, cfg Config, reuseConn *websocket.Conn, whisper bool, onStart func()) *SeamlessSpeaker {
	return &SeamlessSpeaker{tlsCfg: tlsCfg, cfg: cfg, conn: reuseConn, whisper: whisper, onStart: onStart}
}

// Cancel stops TTS cleanly using stdin close + SIGINT (NEVER SIGKILL — SIGKILL can wedge ALSA dmix SHM on Lite 1!).
func (sp *SeamlessSpeaker) Cancel() {
	sp.mu.Lock()
	sp.canceled = true
	conn := sp.conn
	sp.conn = nil
	stdin := sp.stdin
	sp.stdin = nil
	cmd := sp.cmd
	sp.mu.Unlock()

	if conn != nil {
		_ = conn.Close()
	}
	if stdin != nil {
		_ = stdin.Close()
	}
	if cmd != nil && cmd.Process != nil {
		_ = cmd.Process.Signal(syscall.SIGINT)
	}
}

func (sp *SeamlessSpeaker) isCanceled(ctx context.Context) bool {
	if ctx != nil && ctx.Err() != nil {
		return true
	}
	sp.mu.Lock()
	c := sp.canceled
	sp.mu.Unlock()
	return c
}

func (sp *SeamlessSpeaker) Speak(ctx context.Context, text string) error {
	text = strings.TrimSpace(text)
	if text == "" || sp.isCanceled(ctx) {
		return nil
	}
	if sp.whisper && !strings.Contains(text, "is_whisper") {
		text = `<speaker is_whisper="true">` + text
	}

	sp.mu.Lock()
	conn := sp.conn
	sp.mu.Unlock()

	if conn == nil {
		c, err := dialYandexUniproxy(sp.tlsCfg)
		if err != nil {
			return fmt.Errorf("tts dial: %w", err)
		}
		sp.mu.Lock()
		if sp.canceled {
			sp.mu.Unlock()
			c.Close()
			return context.Canceled
		}
		sp.conn = c
		conn = c
		sp.mu.Unlock()
	}

	voice := sp.cfg.Voice
	if voice == "" {
		voice = "shitova.gpu"
	}
	ttsEvent := map[string]any{
		"event": map[string]any{
			"header": map[string]any{
				"namespace": "TTS",
				"name":      "Generate",
				"messageId": randomHex16(),
			},
			"payload": map[string]any{
				"text":    text,
				"lang":    "ru-RU",
				"voice":   voice,
				"emotion": "good",
				"format":  "audio/x-pcm;bit=16;rate=48000",
				"quality": "UltraHigh",
			},
		},
	}
	if err := conn.WriteJSON(ttsEvent); err != nil {
		if sp.isCanceled(ctx) {
			return context.Canceled
		}
		conn.Close()
		c, derr := dialYandexUniproxy(sp.tlsCfg)
		if derr != nil {
			sp.mu.Lock()
			sp.conn = nil
			sp.mu.Unlock()
			return derr
		}
		sp.mu.Lock()
		if sp.canceled {
			sp.mu.Unlock()
			c.Close()
			return context.Canceled
		}
		sp.conn = c
		conn = c
		sp.mu.Unlock()
		if err := conn.WriteJSON(ttsEvent); err != nil {
			return err
		}
	}

	gotAudio := false
	for {
		if sp.isCanceled(ctx) {
			return context.Canceled
		}
		_ = conn.SetReadDeadline(time.Now().Add(15 * time.Second))
		mt, data, err := conn.ReadMessage()
		if err != nil {
			sp.mu.Lock()
			if sp.conn == conn {
				sp.conn = nil
			}
			sp.mu.Unlock()
			conn.Close()
			if sp.isCanceled(ctx) {
				return context.Canceled
			}
			break
		}
		if mt == websocket.BinaryMessage && len(data) > 4 {
			gotAudio = true
			sp.mu.Lock()
			if sp.canceled {
				sp.mu.Unlock()
				return context.Canceled
			}
			if !sp.started {
				sp.started = true
				onStart := sp.onStart
				cmd := exec.Command("aplay", "-q", "-D", sp.cfg.SpkDev, "-f", "S16_LE", "-r", "48000", "-c", "1")
				stdin, err := cmd.StdinPipe()
				if err != nil {
					sp.mu.Unlock()
					return err
				}
				if err := cmd.Start(); err != nil {
					sp.mu.Unlock()
					return err
				}
				sp.cmd = cmd
				sp.stdin = stdin
				sp.mu.Unlock()
				if onStart != nil {
					onStart()
				}
			} else {
				sp.mu.Unlock()
			}

			sp.mu.Lock()
			stdin := sp.stdin
			sp.mu.Unlock()
			if stdin == nil {
				return context.Canceled
			}
			if _, werr := stdin.Write(data[4:]); werr != nil {
				break
			}
		} else if mt == websocket.TextMessage {
			lower := strings.ToLower(string(data))
			if strings.Contains(lower, "streamcontrol") {
				break
			}
		}
	}
	if !gotAudio && !sp.isCanceled(ctx) {
		return fmt.Errorf("yandex TTS returned no audio")
	}
	return nil
}

func (sp *SeamlessSpeaker) Close() {
	sp.mu.Lock()
	stdin := sp.stdin
	sp.stdin = nil
	cmd := sp.cmd
	sp.cmd = nil
	conn := sp.conn
	sp.conn = nil
	sp.mu.Unlock()

	if stdin != nil {
		_ = stdin.Close()
	}
	if cmd != nil {
		_ = cmd.Wait()
	}
	if conn != nil {
		_ = conn.Close()
	}
}

// askOpenCodeWithTools supports OpenAI streaming + up to 4 rounds of tool calling (web_search, fetch_webpage, memory, voice, MCP, native Quasar IPC).
func askOpenCodeWithTools(ctx context.Context, client *http.Client, mcp *MCPManager, quasar *QuasarIPC, mem *MemoryStore, cfg Config, onSetVoice func(string), history []map[string]any, onSentence func(string), onTimerRing func(string)) (string, error) {
	msgs := make([]map[string]any, len(history))
	copy(msgs, history)
	tools := getKatyaTools(mcp)

	for round := 0; round < 7; round++ {
		if ctx.Err() != nil {
			return "", ctx.Err()
		}
		payload := map[string]any{
			"model":    cfg.OpenCodeModel,
			"messages": msgs,
			"stream":   true,
		}
		// On the final round, omit tools so the model is guaranteed to synthesize a final spoken answer
		if round < 6 {
			payload["tools"] = tools
		}
		body, _ := json.Marshal(payload)
		req, err := http.NewRequestWithContext(ctx, "POST", cfg.OpenCodeURL, bytes.NewReader(body))
		if err != nil {
			return "", err
		}
		req.Header.Set("Authorization", "Bearer "+cfg.OpenCodeKey)
		req.Header.Set("Content-Type", "application/json")
		req.Header.Set("x-opencode-session", cfg.OpenCodeSession)
		req.Header.Set("User-Agent", "opencode/1.0")

		resp, err := client.Do(req)
		if err != nil {
			return "", err
		}
		if resp.StatusCode != 200 {
			raw, _ := io.ReadAll(resp.Body)
			resp.Body.Close()
			return "", fmt.Errorf("opencode HTTP %d: %s", resp.StatusCode, string(raw))
		}

		type tcAccum struct {
			ID   string
			Name string
			Args strings.Builder
		}
		var (
			full      strings.Builder
			cur       strings.Builder
			toolCalls = map[int]*tcAccum{}
			sc        = bufio.NewScanner(resp.Body)
		)
		sc.Buffer(make([]byte, 64*1024), 512*1024)

		flushSentence := func() {
			if len(toolCalls) > 0 || ctx.Err() != nil {
				return
			}
			s := cur.String()
			if len([]rune(s)) >= 14 {
				lastEnd := -1
				for i := len(s) - 1; i >= 0; i-- {
					if s[i] == '.' || s[i] == '!' || s[i] == '?' {
						if i == len(s)-1 || s[i+1] == ' ' || s[i+1] == '\n' {
							lastEnd = i
							break
						}
					}
				}
				if lastEnd >= 0 {
					sent := cleanForSpeech(s[:lastEnd+1])
					rest := strings.TrimLeft(s[lastEnd+1:], " \n")
					cur.Reset()
					cur.WriteString(rest)
					if sent != "" && onSentence != nil {
						onSentence(sent)
					}
				}
			}
		}

		for sc.Scan() {
			if ctx.Err() != nil {
				break
			}
			line := strings.TrimSpace(sc.Text())
			if !strings.HasPrefix(line, "data:") {
				continue
			}
			data := strings.TrimSpace(strings.TrimPrefix(line, "data:"))
			if data == "[DONE]" {
				break
			}
			var chunk struct {
				Choices []struct {
					Delta struct {
						Content   string `json:"content"`
						ToolCalls []struct {
							Index    int    `json:"index"`
							ID       string `json:"id"`
							Function struct {
								Name      string `json:"name"`
								Arguments string `json:"arguments"`
							} `json:"function"`
						} `json:"tool_calls"`
					} `json:"delta"`
				} `json:"choices"`
			}
			if err := json.Unmarshal([]byte(data), &chunk); err != nil || len(chunk.Choices) == 0 {
				continue
			}
			delta := chunk.Choices[0].Delta
			for _, tc := range delta.ToolCalls {
				a, ok := toolCalls[tc.Index]
				if !ok {
					a = &tcAccum{}
					toolCalls[tc.Index] = a
				}
				if tc.ID != "" {
					a.ID = tc.ID
				}
				if tc.Function.Name != "" {
					a.Name += tc.Function.Name
				}
				if tc.Function.Arguments != "" {
					a.Args.WriteString(tc.Function.Arguments)
				}
			}
			if delta.Content != "" {
				full.WriteString(delta.Content)
				cur.WriteString(delta.Content)
				flushSentence()
			}
		}
		resp.Body.Close()

		if ctx.Err() != nil {
			return "", ctx.Err()
		}

		if len(toolCalls) > 0 {
			var tcList []map[string]any
			var toolResMsgs []map[string]any
			for i := 0; i < len(toolCalls); i++ {
				tc := toolCalls[i]
				if tc == nil {
					continue
				}
				if tc.ID == "" {
					tc.ID = "call_" + randomHex16()[:8]
				}
				argsStr := tc.Args.String()
				tcList = append(tcList, map[string]any{
					"id":   tc.ID,
					"type": "function",
					"function": map[string]any{
						"name":      tc.Name,
						"arguments": argsStr,
					},
				})
				res := executeTool(client, mcp, quasar, mem, onSetVoice, tc.Name, argsStr, onTimerRing)
				preview := res
				if len([]rune(preview)) > 180 {
					preview = string([]rune(preview)[:180]) + "..."
				}
				log.Printf("[TOOL-RES] %s -> %s", tc.Name, preview)
				toolResMsgs = append(toolResMsgs, map[string]any{
					"role":         "tool",
					"tool_call_id": tc.ID,
					"content":      res,
				})
			}
			assistantMsg := map[string]any{
				"role":       "assistant",
				"tool_calls": tcList,
			}
			if full.Len() > 0 {
				assistantMsg["content"] = full.String()
			}
			msgs = append(msgs, assistantMsg)
			msgs = append(msgs, toolResMsgs...)
			continue
		}

		if rem := cleanForSpeech(cur.String()); rem != "" && onSentence != nil {
			onSentence(rem)
		}
		return cleanForSpeech(full.String()), nil
	}
	return "", fmt.Errorf("too many tool rounds")
}
