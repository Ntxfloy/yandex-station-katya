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

// PCAudioReceiver receives ultra-low-latency 48 kHz Stereo S16_LE PCM over UDP :17788
// (packet format: 4-byte "KAST" magic + 4-byte seq uint32 LE + raw 48kHz stereo S16_LE PCM).
// Smoothly ducks volume to -16 dB while Katya or Alice is active, and closes aplay cleanly with SIGINT (never SIGKILL!).
type PCAudioReceiver struct {
	port       int
	spkDev     string
	shouldDuck func() bool

	active    atomic.Bool
	ducking   atomic.Bool
	lastPktNs atomic.Int64
	pktsRecv  atomic.Uint64
	remoteIP  atomic.Value

	mu       sync.Mutex
	cmd      *exec.Cmd
	stdin    io.WriteCloser
	curGain  float64
	writeCh  chan []byte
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
		writeCh:    make(chan []byte, 8), // 40ms hard cap: prevents latency drift!
	}
	r.remoteIP.Store("")
	go r.udpLoop()
	go r.playbackLoop()
	return r
}

func (r *PCAudioReceiver) Status() map[string]any {
	ip, _ := r.remoteIP.Load().(string)
	return map[string]any{
		"port":     r.port,
		"active":   r.active.Load(),
		"ducking":  r.ducking.Load(),
		"packets":  r.pktsRecv.Load(),
		"sender":   ip,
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
	_ = conn.SetReadBuffer(64 * 1024)
	log.Printf("[PC-AUDIO] Ultra-low-latency receiver listening on UDP :%d (48kHz stereo S16_LE)", r.port)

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
		// Anti-drift: keep queue <= 4 packets (20ms) so latency never accumulates over time
		for len(r.writeCh) >= 5 {
			select {
			case <-r.writeCh:
			default:
			}
		}
		select {
		case r.writeCh <- pcm:
		default:
		}
	}
}

func (r *PCAudioReceiver) openPlayer() error {
	// Exact dmix-aligned ultra-low-latency: period=20ms (matches dmix 960 frames!), buffer=40ms (2 periods), start-delay=20ms (1 period)!
	cmd := exec.Command("aplay", "-D", r.spkDev, "-f", "S16_LE", "-r", "48000", "-c", "2",
		"--period-time=20000", "--buffer-time=40000", "--start-delay=20000")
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
	log.Printf("[PC-AUDIO] Stream started -> aplay (%s, 48kHz stereo, 40ms buf / 20ms start)", r.spkDev)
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
		// NEVER SIGKILL aplay on dmix! Clean stdin close + SIGINT only.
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

	for {
		select {
		case pcm := <-r.writeCh:
			if !r.active.Load() {
				if err := r.openPlayer(); err != nil {
					log.Printf("[PC-AUDIO] aplay open err: %v", err)
					continue
				}
			}
			idleTimer.Reset(1500 * time.Millisecond)

			target := 1.0
			if r.shouldDuck != nil && r.shouldDuck() {
				target = 0.16 // -16 dB smooth ducking during Katya/Alice voice
				r.ducking.Store(true)
			} else {
				r.ducking.Store(false)
			}

			// Apply smooth gain ramp per 5ms chunk (fast attack ~40ms, smooth release ~250ms)
			if r.curGain != target || target < 0.999 {
				step := 0.002 // release
				if target < r.curGain {
					step = 0.015 // fast duck attack
				}
				for i := 0; i+3 < len(pcm); i += 4 {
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
					l := int16(float64(int16(binary.LittleEndian.Uint16(pcm[i:]))) * r.curGain)
					rr := int16(float64(int16(binary.LittleEndian.Uint16(pcm[i+2:]))) * r.curGain)
					binary.LittleEndian.PutUint16(pcm[i:], uint16(l))
					binary.LittleEndian.PutUint16(pcm[i+2:], uint16(rr))
				}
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
