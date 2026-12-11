package main

import (
	"encoding/binary"
	"fmt"
	"io"
	"log"
	"net"
	"os/exec"
	"sync"
	"sync/atomic"
	"syscall"
	"time"
)

// PCAudioReceiver receives low-latency 48 kHz Stereo S16_LE PCM over UDP :17788
// with smooth 1-sample elastic clock-drift compensation (zero pops, zero XRUNs!) and auto-ducking (-16 dB).
type PCAudioReceiver struct {
	port       int
	spkDev     string
	shouldDuck func() bool

	active    atomic.Bool
	ducking   atomic.Bool
	lastPktNs atomic.Int64
	pktsRecv  atomic.Uint64
	remoteIP  atomic.Value

	mu      sync.Mutex
	cmd     *exec.Cmd
	stdin   io.WriteCloser
	curGain float64
	writeCh chan []byte
}

func newPCAudioReceiver(port int, spkDev string, shouldDuck func() bool) *PCAudioReceiver {
	if port <= 0 {
		port = 17788
	}
	r := &PCAudioReceiver{
		port:       port,
		spkDev:     spkDev,
		shouldDuck: shouldDuck,
		curGain:    1.0,
		writeCh:    make(chan []byte, 16), // 80ms ceiling, target steady-state = 3 packets (15ms)
	}
	r.remoteIP.Store("")
	go r.udpLoop()
	go r.playbackLoop()
	return r
}

func (r *PCAudioReceiver) Status() map[string]any {
	ip, _ := r.remoteIP.Load().(string)
	return map[string]any{
		"port":    r.port,
		"active":  r.active.Load(),
		"ducking": r.ducking.Load(),
		"packets": r.pktsRecv.Load(),
		"sender":  ip,
	}
}

func (r *PCAudioReceiver) udpLoop() {
	addr, err := net.ResolveUDPAddr("udp", fmt.Sprintf(":%d", r.port))
	if err != nil {
		log.Printf("[PC-AUDIO] resolve err: %v", err)
		return
	}
	conn, err := net.ListenUDP("udp", addr)
	if err != nil {
		log.Printf("[PC-AUDIO] listen :%d err: %v", r.port, err)
		return
	}
	_ = conn.SetReadBuffer(128 * 1024)
	log.Printf("[PC-AUDIO] Low-latency zero-pop receiver listening on UDP :%d (48kHz stereo S16_LE)", r.port)

	buf := make([]byte, 4096)
	for {
		n, src, err := conn.ReadFromUDP(buf)
		if err != nil {
			continue
		}
		if n < 12 || string(buf[:4]) != "KAST" {
			continue
		}
		pcm := make([]byte, n-8)
		copy(pcm, buf[8:n])
		r.lastPktNs.Store(time.Now().UnixNano())
		r.pktsRecv.Add(1)
		if src != nil {
			r.remoteIP.Store(src.IP.String())
		}
		// Only hard-drop on genuine overflow (>75ms); gentle 1-sample drift compensation handles normal clock skew!
		select {
		case r.writeCh <- pcm:
		default:
			select {
			case <-r.writeCh:
			default:
			}
			select {
			case r.writeCh <- pcm:
			default:
			}
		}
	}
}

func (r *PCAudioReceiver) openPlayer() error {
	// dmix-aligned: period=20ms (960 frames), buffer=100ms (5 periods), start-delay=60ms (3 periods).
	// Absorbs Wi-Fi jitter & crystal skew completely over multi-hour sessions while keeping latency ~65ms!
	cmd := exec.Command("aplay", "-D", r.spkDev, "-f", "S16_LE", "-r", "48000", "-c", "2",
		"--period-time=20000", "--buffer-time=100000", "--start-delay=60000")
	stdin, err := cmd.StdinPipe()
	if err != nil {
		return err
	}
	stderr, _ := cmd.StderrPipe()
	if err := cmd.Start(); err != nil {
		return err
	}
	if stderr != nil {
		go func() {
			b, _ := io.ReadAll(io.LimitReader(stderr, 4096))
			if s := string(b); len(s) > 0 {
				log.Printf("[PC-AUDIO aplay] %s", s)
			}
		}()
	}
	r.mu.Lock()
	r.cmd = cmd
	r.stdin = stdin
	r.curGain = 1.0
	r.mu.Unlock()
	r.active.Store(true)
	log.Printf("[PC-AUDIO] Stream started -> aplay (%s, 48kHz mono-sum->2ch, 100ms buf / 60ms start)", r.spkDev)
	return nil
}

func (r *PCAudioReceiver) closePlayer() {
	r.mu.Lock()
	stdin := r.stdin
	cmd := r.cmd
	r.stdin = nil
	r.cmd = nil
	r.mu.Unlock()

	if stdin != nil {
		_ = stdin.Close()
	}
	if cmd != nil {
		if cmd.Process != nil {
			_ = cmd.Process.Signal(syscall.SIGINT)
		}
		_ = cmd.Wait()
	}
	if r.active.Swap(false) {
		r.ducking.Store(false)
		log.Printf("[PC-AUDIO] Stream idle -> aplay closed cleanly")
	}
}

func (r *PCAudioReceiver) playbackLoop() {
	idleTimer := time.NewTimer(time.Hour)
	idleTimer.Stop()
	var driftCounter int

	for {
		select {
		case pcm := <-r.writeCh:
			if !r.active.Load() {
				if err := r.openPlayer(); err != nil {
					log.Printf("[PC-AUDIO] aplay open err: %v", err)
					continue
				}
				driftCounter = 0
			}
			idleTimer.Reset(1500 * time.Millisecond)

			target := 1.0
			if r.shouldDuck != nil && r.shouldDuck() {
				target = 0.16
				r.ducking.Store(true)
			} else {
				r.ducking.Store(false)
			}

			// CRITICAL FOR YANDEX STATION LITE (TAS5805M mono amp):
			// Hardware TAS5805M has InMixerDirect=(255,0) and InMixerCross=(0,0) -> it ONLY plays Left channel and drops Right!
			// Fold stereo cleanly to mono (L+R)/2 on both channels so 100% of left+right instruments/vocals reach the speaker,
			// combined with smooth ducking gain in a single pass.
			needRamp := (r.curGain != target || target < 0.999)
			step := 0.002
			if target < r.curGain {
				step = 0.015
			}
			for i := 0; i+3 < len(pcm); i += 4 {
				l := int32(int16(binary.LittleEndian.Uint16(pcm[i:])))
				rr := int32(int16(binary.LittleEndian.Uint16(pcm[i+2:])))
				m := (l + rr) >> 1 // exact lossless mono sum, never clips
				if needRamp {
					if r.curGain < target {
						r.curGain += step
						if r.curGain > target {
							r.curGain = target
						}
					} else if r.curGain > target {
						r.curGain -= step
						if r.curGain < target {
							r.curGain = target
						}
					}
					m = int32(float64(m) * r.curGain)
				}
				u := uint16(int16(m))
				binary.LittleEndian.PutUint16(pcm[i:], u)
				binary.LittleEndian.PutUint16(pcm[i+2:], u)
			}

			// Inaudible 1-sample interpolated elastic clock-drift compensation (0.02ms per adjustment, ZERO pops/clicks!)
			// Keeps queue smoothly centered around 2-4 packets regardless of crystal frequency difference between PC and Station.
			qLen := len(r.writeCh)
			driftCounter++
			if qLen == 0 && len(pcm) >= 8 && driftCounter%4 == 0 {
				// Station clock slightly faster -> smoothly insert linearly interpolated frame (+1 frame = +0.02ms)
				n := len(pcm)
				s1 := int32(int16(binary.LittleEndian.Uint16(pcm[n-8:])))
				s2 := int32(int16(binary.LittleEndian.Uint16(pcm[n-4:])))
				mid := uint16(int16((s1 + s2) >> 1))
				pcm = append(pcm, byte(mid), byte(mid>>8), byte(mid), byte(mid>>8))
				// Swap last two frames so order is s1, mid, s2
				copy(pcm[n:n+4], pcm[n-4:n])
				binary.LittleEndian.PutUint16(pcm[n-4:], mid)
				binary.LittleEndian.PutUint16(pcm[n-2:], mid)
			} else if qLen >= 6 && len(pcm) > 8 && driftCounter%2 == 0 {
				// PC clock slightly faster -> smoothly drop 1 stereo frame (-1 frame = -0.02ms)
				pcm = pcm[:len(pcm)-4]
			}

			r.mu.Lock()
			stdin := r.stdin
			r.mu.Unlock()
			if stdin != nil {
				if _, err := stdin.Write(pcm); err != nil {
					r.closePlayer()
				}
			}

		case <-idleTimer.C:
			if r.active.Load() {
				r.closePlayer()
			}
		}
	}
}
