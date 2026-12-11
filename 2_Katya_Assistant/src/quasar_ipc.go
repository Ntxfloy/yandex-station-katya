package main

import (
	"context"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"math"
	"net"
	"os"
	"os/exec"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"time"
)

// QuasarIPC provides native zero-CGO loopback TCP communication with maind:
//   - yio_audio (9850): post-AEC + post-NS 16 kHz mono PCM ("vqe_0")
//   - aliced (9875): live AliceState monitor + instant CancelAlice / PlaybackControl
//   - iohub_clients (9910) + stereo_pair (9921): native volume synced with LED ring & Yandex Home app
type QuasarIPC struct {
	audioPort   int
	alicedPort  int
	controlPort int
	statePort   int

	aliceState         atomic.Int32 // 0=IDLE, 1=LISTENING, 2=SPEAKING, 3=BUSY, 5=SHAZAM
	lastActiveNano     atomic.Int64
	suppressTTSUntilNs atomic.Int64
	nativeVolume       atomic.Int32 // 0..100
	nativeMuted        atomic.Bool
	vqeConnected       atomic.Bool
	vqeLiveRMS         atomic.Int32
	vqeLiveGainX10     atomic.Int32
	onStopCmd          func(phrase string)

	cliMu    sync.Mutex
	cliCmd   *exec.Cmd
	cliStdin io.WriteCloser
}

func newQuasarIPC(onStopCmd func(phrase string)) *QuasarIPC {
	q := &QuasarIPC{
		audioPort:   9850,
		alicedPort:  9875,
		controlPort: 9910,
		statePort:   9921,
		onStopCmd:   onStopCmd,
	}
	q.nativeVolume.Store(50)
	q.loadPorts("/system/vendor/quasar/quasar.cfg")
	go q.watchAliceLoop()
	go q.watchVolumeLoop()
	return q
}

func (q *QuasarIPC) loadPorts(cfgPath string) {
	b, err := os.ReadFile(cfgPath)
	if err != nil {
		return
	}
	var cfg struct {
		Audio   struct{ Port int `json:"port"` } `json:"yio_audio"`
		Aliced  struct{ Port int `json:"port"` } `json:"aliced"`
		Control struct{ Port int `json:"port"` } `json:"iohub_clients"`
		State   struct{ Port int `json:"port"` } `json:"stereo_pair"`
	}
	if json.Unmarshal(b, &cfg) != nil {
		return
	}
	if cfg.Audio.Port > 0 {
		q.audioPort = cfg.Audio.Port
	}
	if cfg.Aliced.Port > 0 {
		q.alicedPort = cfg.Aliced.Port
	}
	if cfg.Control.Port > 0 {
		q.controlPort = cfg.Control.Port
	}
	if cfg.State.Port > 0 {
		q.statePort = cfg.State.Port
	}
}

// --- Zero-dependency minimal protobuf wire helpers ---

func pbNext(data []byte, off *int) (num, wire uint64, val []byte, vint uint64, err error) {
	key, n := binary.Uvarint(data[*off:])
	if n <= 0 || key>>3 == 0 {
		return 0, 0, nil, 0, errors.New("bad pb key")
	}
	*off += n
	num, wire = key>>3, key&7
	var sz int
	switch wire {
	case 0:
		vint, n = binary.Uvarint(data[*off:])
		if n <= 0 {
			return 0, 0, nil, 0, errors.New("bad pb varint")
		}
		*off += n
		return
	case 1:
		sz = 8
	case 2:
		l, n := binary.Uvarint(data[*off:])
		if n <= 0 || l > uint64(len(data)) {
			return 0, 0, nil, 0, errors.New("bad pb bytes len")
		}
		*off += n
		sz = int(l)
	case 5:
		sz = 4
	default:
		return 0, 0, nil, 0, errors.New("bad pb wire")
	}
	if sz > len(data)-*off {
		return 0, 0, nil, 0, errors.New("truncated pb")
	}
	val = data[*off : *off+sz]
	*off += sz
	return
}

func pbAppendTag(dst []byte, field, wire uint64) []byte {
	return binary.AppendUvarint(dst, field<<3|wire)
}

func pbAppendVarint(dst []byte, field, v uint64) []byte {
	dst = pbAppendTag(dst, field, 0)
	return binary.AppendUvarint(dst, v)
}

func pbAppendBytes(dst []byte, field uint64, b []byte) []byte {
	dst = pbAppendTag(dst, field, 2)
	dst = binary.AppendUvarint(dst, uint64(len(b)))
	return append(dst, b...)
}

func pbWriteQuasarFrame(w io.Writer, member uint64, body []byte) error {
	p := make([]byte, 4, 24+len(body))
	p = pbAppendBytes(p, 252, body)
	p = pbAppendVarint(p, 253, member)
	binary.LittleEndian.PutUint32(p[:4], uint32(len(p)-4))
	_, err := w.Write(p)
	return err
}

func pbReadQuasarFrame(r io.Reader, buf *[]byte) (member uint64, body []byte, raw []byte, err error) {
	var hdr [4]byte
	if _, err = io.ReadFull(r, hdr[:]); err != nil {
		return
	}
	n := binary.LittleEndian.Uint32(hdr[:])
	if n == 0 || n > 4*1024*1024 {
		err = fmt.Errorf("bad frame len %d", n)
		return
	}
	if cap(*buf) < int(n) {
		*buf = make([]byte, n)
	}
	raw = (*buf)[:n]
	if _, err = io.ReadFull(r, raw); err != nil {
		return
	}
	for off := 0; off < len(raw); {
		num, wire, val, vint, perr := pbNext(raw, &off)
		if perr != nil {
			err = perr
			return
		}
		if num == 252 && wire == 2 {
			body = val
		} else if num == 253 && wire == 0 {
			member = vint
		}
	}
	return
}

func pbBytesField(data []byte, target uint64) []byte {
	for off := 0; off < len(data); {
		num, wire, val, _, err := pbNext(data, &off)
		if err != nil {
			return nil
		}
		if num == target && wire == 2 {
			return val
		}
	}
	return nil
}

// --- 1. Post-AEC / Post-NS 16 kHz Mono Audio Stream (yio_audio:9850, channel "vqe_0") ---

func (q *QuasarIPC) StreamVQEAudio(ctx context.Context, gain float64, onPCM func(pcm16 []byte)) {
	for {
		if ctx.Err() != nil {
			return
		}
		err := q.streamVQEOnce(ctx, gain, onPCM)
		q.vqeConnected.Store(false)
		if ctx.Err() != nil {
			return
		}
		log.Printf("[VQE] yio_audio:%d disconnected (%v), reconnecting in 1s...", q.audioPort, err)
		time.Sleep(time.Second)
	}
}

func (q *QuasarIPC) streamVQEOnce(ctx context.Context, gain float64, onPCM func(pcm16 []byte)) error {
	var d net.Dialer
	d.Timeout = 3 * time.Second
	conn, err := d.DialContext(ctx, "tcp", fmt.Sprintf("127.0.0.1:%d", q.audioPort))
	if err != nil {
		return err
	}
	defer conn.Close()

	// IOChannelRequest (member 159): field 2 (request_all) + field 3 (request_vqe)
	req := pbAppendBytes(nil, 2, nil)
	req = pbAppendBytes(req, 3, nil)
	if err := pbWriteQuasarFrame(conn, 159, req); err != nil {
		return err
	}
	log.Printf("[VQE] Subscribed to post-AEC channel vqe_0 on 127.0.0.1:%d (gain=%.1fx)", q.audioPort, gain)
	q.vqeConnected.Store(true)

	var buf []byte
	var out []byte
	loggedFirst := false
	// Clean speech-band front-end for KWS & ASR during loud music:
	//   1) 2nd-order Butterworth High-Pass Filter @ 180 Hz removes speaker-enclosure sub-bass/bass rumble
	//      that linear AEC cannot cancel, preventing bass from masking quiet "катя" consonants (1.5-6 kHz).
	//   2) Fixed gain (default 85x) + linear pass-through up to 85% FS (soft-knee limiter ONLY above 27850)
	//      so quiet speech sits right in Sherpa-ONNX's sweet spot with ZERO intermodulation from residual bass.
	fixedGain := gain
	if fixedGain < 20.0 {
		fixedGain = 85.0
	}
	const (
		hpfFc = 180.0
		hpfFs = 16000.0
	)
	w0 := 2.0 * math.Pi * hpfFc / hpfFs
	cosW := math.Cos(w0)
	alpha := math.Sin(w0) / math.Sqrt2
	a0 := 1.0 + alpha
	b0 := ((1.0 + cosW) * 0.5) / a0
	b1 := -(1.0 + cosW) / a0
	b2 := b0
	a1 := (-2.0 * cosW) / a0
	a2 := (1.0 - alpha) / a0
	var x1, x2, y1, y2 float64

	for {
		if ctx.Err() != nil {
			return ctx.Err()
		}
		_ = conn.SetReadDeadline(time.Now().Add(5 * time.Second))
		member, body, _, err := pbReadQuasarFrame(conn, &buf)
		if err != nil {
			return err
		}
		if member != 158 || len(body) == 0 {
			continue
		}
		// IOAudioChannelsData { repeated IOAudioChannelData channels = 1 }
		for off := 0; off < len(body); {
			num, wire, ch, _, perr := pbNext(body, &off)
			if perr != nil {
				break
			}
			if num != 1 || wire != 2 {
				continue
			}
			name, data, ok := parseAudioChannel(ch)
			if !ok || name != "vqe_0" || len(data) < 2 {
				continue
			}
			nSamp := len(data) / 2
			if cap(out) < len(data) {
				out = make([]byte, len(data))
			}
			out = out[:len(data)]
			var maxAbs int32
			var outSumSq float64
			const knee = 27850.0
			const head = 32500.0 - knee
			for i := 0; i < nSamp; i++ {
				x0 := float64(int16(binary.LittleEndian.Uint16(data[i*2:])))
				// 2nd-order Butterworth HPF @ 180 Hz
				y0 := b0*x0 + b1*x1 + b2*x2 - a1*y1 - a2*y2
				x2, x1 = x1, x0
				y2, y1 = y1, y0

				v := y0 * fixedGain
				// Pure linear below ±27850 (zero intermodulation!), smooth soft-knee ceiling only on loud peaks
				if v > knee {
					v = knee + head*math.Tanh((v-knee)/head)
				} else if v < -knee {
					v = -knee - head*math.Tanh((-v-knee)/head)
				}
				iv := int16(math.Round(v))
				outSumSq += v * v
				if int32(iv) > maxAbs {
					maxAbs = int32(iv)
				} else if -int32(iv) > maxAbs {
					maxAbs = -int32(iv)
				}
				binary.LittleEndian.PutUint16(out[i*2:], uint16(iv))
			}
			q.vqeLiveRMS.Store(int32(math.Sqrt(outSumSq / float64(nSamp))))
			q.vqeLiveGainX10.Store(int32(fixedGain * 10))
			if !loggedFirst {
				loggedFirst = true
				log.Printf("[VQE] First vqe_0 HPF180+linear frame! bytes=%d gain=%.1fx peak=%d", len(out), fixedGain, maxAbs)
			}
			onPCM(out)
		}
	}
}

func parseAudioChannel(ch []byte) (name string, data []byte, ok bool) {
	rate, format := uint64(16000), uint64(1)
	for off := 0; off < len(ch); {
		num, wire, val, vint, err := pbNext(ch, &off)
		if err != nil {
			return "", nil, false
		}
		switch {
		case num == 2 && wire == 2:
			name = string(val)
		case num == 3 && wire == 2:
			data = val
		case num == 7 && wire == 0:
			rate = vint
		case num == 8 && wire == 0:
			format = vint
		}
	}
	return name, data, rate == 16000 && format == 1
}

// --- 2. Live AliceState Watcher + Instant Cancel / Media Control (aliced:9875) ---

func (q *QuasarIPC) watchAliceLoop() {
	for {
		conn, err := net.DialTimeout("tcp", fmt.Sprintf("127.0.0.1:%d", q.alicedPort), 3*time.Second)
		if err != nil {
			time.Sleep(2 * time.Second)
			continue
		}
		var buf []byte
		for {
			_ = conn.SetReadDeadline(time.Now().Add(60 * time.Second))
			member, body, raw, err := pbReadQuasarFrame(conn, &buf)
			if err != nil {
				break
			}
			// Also watch CommandSpotterCapability (member 210) for wake-word-free "стоп" / "хватит"
			var remPayload []byte
			if member == 210 {
				remPayload = body
			} else if member == 0 {
				remPayload = pbBytesField(raw, 210)
			}
			if len(remPayload) > 0 && q.onStopCmd != nil {
				capName := string(pbBytesField(remPayload, 7))
				if capName == "CommandSpotterCapability" {
					f15 := pbBytesField(remPayload, 15)
					phrase := strings.ToLower(strings.TrimSpace(string(pbBytesField(f15, 3))))
					if phrase == "стоп" || phrase == "хватит" || phrase == "тихо" || phrase == "замолчи" || phrase == "отмена" {
						log.Printf("[ALICE-IPC] CommandSpotter caught %q -> stopping Katya!", phrase)
						q.onStopCmd(phrase)
					}
				}
			}

			var alicePayload []byte
			if member == 3 {
				alicePayload = body
			} else if member == 0 {
				alicePayload = pbBytesField(raw, 3)
			}
			if len(alicePayload) == 0 {
				continue
			}
			for off := 0; off < len(alicePayload); {
				num, wire, _, vint, perr := pbNext(alicePayload, &off)
				if perr != nil {
					break
				}
				if num == 1 && wire == 0 {
					st := int32(vint)
					prev := q.aliceState.Swap(st)
					if st == 1 || st == 2 || st == 3 || st == 5 {
						q.lastActiveNano.Store(time.Now().UnixNano())
					} else if prev == 1 || prev == 2 || prev == 3 || prev == 5 {
						q.lastActiveNano.Store(time.Now().UnixNano())
					}
					if prev != st {
						log.Printf("[ALICE-IPC] State: %d -> %d (%s)", prev, st, q.AliceStateName())
					}
					// If Katya just delegated a music/smart-home command, silence Alice's duplicate voice confirmation
					// using STOP_TTS (14) ONLY — music/action still executes cleanly!
					if st == 2 && time.Now().UnixNano() < q.suppressTTSUntilNs.Load() {
						log.Printf("[ALICE-IPC] Suppressing duplicate Alice TTS during delegated command!")
						go q.StopAliceTTSOnly()
					}
					break
				}
			}
		}
		conn.Close()
		time.Sleep(time.Second)
	}
}

func (q *QuasarIPC) AliceState() int {
	return int(q.aliceState.Load())
}

func (q *QuasarIPC) AliceStateName() string {
	switch q.aliceState.Load() {
	case 0, 6:
		return "IDLE"
	case 1:
		return "LISTENING"
	case 2:
		return "SPEAKING"
	case 3:
		return "BUSY"
	case 5:
		return "SHAZAM"
	default:
		return fmt.Sprintf("STATE_%d", q.aliceState.Load())
	}
}

// AliceIsActive returns true while Alice is listening/speaking/thinking/shazam or within 450ms settle window.
func (q *QuasarIPC) AliceIsActive() bool {
	st := q.aliceState.Load()
	if st == 1 || st == 2 || st == 3 || st == 5 {
		return true
	}
	last := q.lastActiveNano.Load()
	return last > 0 && time.Since(time.Unix(0, last)) < 450*time.Millisecond
}

func (q *QuasarIPC) IsMicMuted() bool {
	b, err := os.ReadFile("/data/quasar/data/is_speaker_muted")
	if err != nil {
		return false
	}
	return strings.TrimSpace(string(b)) == "1"
}

func (q *QuasarIPC) sendRemoting(capName string, methodField uint64, methodBody []byte) error {
	conn, err := net.DialTimeout("tcp", fmt.Sprintf("127.0.0.1:%d", q.alicedPort), 2*time.Second)
	if err != nil {
		return err
	}
	defer conn.Close()
	_ = conn.SetDeadline(time.Now().Add(1500 * time.Millisecond))
	r := pbAppendBytes(nil, 7, []byte(capName))
	r = pbAppendBytes(r, methodField, methodBody)
	if err := pbWriteQuasarFrame(conn, 210, r); err != nil {
		return err
	}
	time.Sleep(40 * time.Millisecond)
	return nil
}

// SuppressAliceTTS silences ONLY Alice's voice confirmation (STOP_TTS=14) for the given window
// while keeping delegated actions (Yandex Music / Smart Home) running cleanly!
func (q *QuasarIPC) SuppressAliceTTS(d time.Duration) {
	q.suppressTTSUntilNs.Store(time.Now().Add(d).UnixNano())
}

func (q *QuasarIPC) StopAliceTTSOnly() {
	_ = q.sendRemoting("AliceCapability", 8, pbAppendVarint(nil, 1, 14)) // 14 = STOP_TTS
}

// CancelAlice immediately stops Alice dialog/TTS/queue over native TCP IPC (<2ms).
func (q *QuasarIPC) CancelAlice() {
	if !q.AliceIsActive() {
		return
	}
	conn, err := net.DialTimeout("tcp", fmt.Sprintf("127.0.0.1:%d", q.alicedPort), 1500*time.Millisecond)
	if err != nil {
		return
	}
	defer conn.Close()
	_ = conn.SetDeadline(time.Now().Add(1500 * time.Millisecond))
	// 6 = CANCEL_DIALOG_AND_CLEAR_QUEUE, 14 = STOP_TTS, 3 = STOP_CONVERSATION
	for _, m := range []uint64{6, 14, 3} {
		body := pbAppendVarint(nil, 1, m)
		r := pbAppendBytes(nil, 7, []byte("AliceCapability"))
		r = pbAppendBytes(r, 8, body)
		_ = pbWriteQuasarFrame(conn, 210, r)
	}
	time.Sleep(40 * time.Millisecond)
}

func (q *QuasarIPC) ControlMedia(action string) {
	// PlaybackControlCapability (field 13): 0=PLAY, 1=PAUSE, 2=TOGGLE, 6=NEXT, 7=PREV
	var code uint64
	switch action {
	case "play":
		code = 2 // toggle/resume
	case "pause":
		code = 1
	case "next":
		code = 6
	case "prev":
		code = 7
	default:
		return
	}
	_ = q.sendRemoting("PlaybackControlCapability", 13, pbAppendVarint(nil, 1, code))
}

// SendTextToAlice delegates Yandex Music / Smart Home commands via maind --cli.
func (q *QuasarIPC) SendTextToAlice(text string) {
	text = strings.ReplaceAll(text, "\n", " ")
	q.cliMu.Lock()
	if q.cliStdin == nil {
		cmd := exec.Command("/system/vendor/quasar/maind", "--cli")
		cmd.Env = append(os.Environ(), "LD_LIBRARY_PATH=/system/vendor/quasar/libs")
		if stdin, err := cmd.StdinPipe(); err == nil {
			cmd.Stdout = io.Discard
			cmd.Stderr = io.Discard
			if cmd.Start() == nil {
				q.cliCmd = cmd
				q.cliStdin = stdin
				go func() {
					_ = cmd.Wait()
					q.cliMu.Lock()
					q.cliStdin = nil
					q.cliCmd = nil
					q.cliMu.Unlock()
				}()
			}
		}
	}
	if q.cliStdin != nil {
		_, _ = io.WriteString(q.cliStdin, "q\n"+text+"\n")
	}
	q.cliMu.Unlock()
}

// --- 3. Native Volume with LED Ring + Yandex Home App Sync (9910 / 9921) ---

func (q *QuasarIPC) watchVolumeLoop() {
	for {
		conn, err := net.DialTimeout("tcp", fmt.Sprintf("127.0.0.1:%d", q.statePort), 3*time.Second)
		if err != nil {
			time.Sleep(3 * time.Second)
			continue
		}
		var buf []byte
		for {
			_ = conn.SetReadDeadline(time.Now().Add(120 * time.Second))
			member, body, raw, err := pbReadQuasarFrame(conn, &buf)
			if err != nil {
				break
			}
			var payload []byte
			if member == 198 {
				payload = body
			} else if member == 0 {
				payload = pbBytesField(raw, 198)
			}
			if len(payload) == 0 {
				continue
			}
			state := pbBytesField(payload, 1)
			volMsg := pbBytesField(state, 11)
			if len(volMsg) == 0 {
				continue
			}
			for off := 0; off < len(volMsg); {
				num, wire, val, vint, perr := pbNext(volMsg, &off)
				if perr != nil {
					break
				}
				if num == 3 && wire == 0 {
					q.nativeMuted.Store(vint != 0)
				} else if num == 6 && wire == 5 && len(val) == 4 {
					pct := int(math.Round(float64(math.Float32frombits(binary.LittleEndian.Uint32(val)))))
					if pct >= 0 && pct <= 100 {
						q.nativeVolume.Store(int32(pct))
					}
				}
			}
		}
		conn.Close()
		time.Sleep(2 * time.Second)
	}
}

func (q *QuasarIPC) GetVolume() int {
	v := int(q.nativeVolume.Load())
	if v >= 0 && v <= 100 {
		return v
	}
	if b, err := os.ReadFile("/data/quasar/data/last_vendor_volume"); err == nil {
		if n, err := strconv.Atoi(strings.TrimSpace(string(b))); err == nil && n >= 0 && n <= 20 {
			return n * 5
		}
	}
	return getCurrentVolume()
}

// SetVolume sends native Quasar IOControl(88) volume_set(254) so LED ring + Yandex Home app stay in sync!
func (q *QuasarIPC) SetVolume(pct int) int {
	if pct < 0 {
		pct = 0
	}
	if pct > 100 {
		pct = 100
	}
	wanted := int(math.Round(float64(pct)/5.0)) * 5
	if err := q.sendNativeVolumeSet(wanted); err == nil {
		q.nativeVolume.Store(int32(wanted))
		return wanted
	}
	// Fallback to ALSA amixer if IPC unavailable
	return setSystemVolume(wanted)
}

func (q *QuasarIPC) sendNativeVolumeSet(percent int) error {
	var typed [7]byte
	typed[0] = 13 // field 1, fixed32
	binary.LittleEndian.PutUint32(typed[1:5], math.Float32bits(float32(percent)))
	typed[5], typed[6] = 24, 1 // field 3 = Source Button (shows LED level, no beep)

	d := make([]byte, 0, 64)
	d = pbAppendBytes(d, 1, []byte("directive"))
	d = pbAppendBytes(d, 2, []byte("volume_set"))
	d = pbAppendVarint(d, 4, 1)   // IgnoreAnswer = true
	d = pbAppendBytes(d, 15, typed[:])
	d = pbAppendVarint(d, 20, 254) // DirectiveType = VolumeSet

	dirList := pbAppendBytes(nil, 1, d)
	extDirs := pbAppendBytes(nil, 1, dirList)
	ioCtrl := pbAppendBytes(nil, 95, extDirs)

	conn, err := net.DialTimeout("tcp", fmt.Sprintf("127.0.0.1:%d", q.controlPort), 2*time.Second)
	if err != nil {
		return err
	}
	defer conn.Close()
	_ = conn.SetWriteDeadline(time.Now().Add(2 * time.Second))
	return pbWriteQuasarFrame(conn, 88, ioCtrl)
}
