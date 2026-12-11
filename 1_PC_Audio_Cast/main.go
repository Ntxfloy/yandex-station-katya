//go:build windows

package main

import (
	"encoding/binary"
	"encoding/json"
	"flag"
	"fmt"
	"math"
	"net"
	"net/http"
	"os"
	"os/signal"
	"strings"
	"sync"
	"syscall"
	"time"
	"unsafe"
)

type GUID struct {
	Data1 uint32
	Data2 uint16
	Data3 uint16
	Data4 [8]byte
}

type propKey struct {
	fmtid GUID
	pid   uint32
}

type propVariant struct {
	vt  uint16
	r1  uint16
	r2  uint16
	r3  uint16
	ptr uintptr
	pad uintptr
}

var (
	clsidMMDeviceEnumerator = GUID{0xBCDE0395, 0xE52F, 0x467C, [8]byte{0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E}}
	iidIMMDeviceEnumerator  = GUID{0xA95664D2, 0x9614, 0x4F35, [8]byte{0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6}}
	iidIAudioClient         = GUID{0x1CB9AD4C, 0xDBFA, 0x4C32, [8]byte{0xB1, 0x78, 0xC2, 0xF5, 0x68, 0xA7, 0x03, 0xB2}}
	iidIAudioCaptureClient  = GUID{0xC8ADBD64, 0xE71E, 0x48A0, [8]byte{0xA4, 0xDE, 0x18, 0x5C, 0x39, 0x5C, 0xD3, 0x17}}
	iidIAudioEndpointVolume = GUID{0x5CDF2C82, 0x841E, 0x4546, [8]byte{0x97, 0x22, 0x0C, 0xF7, 0x40, 0x78, 0x22, 0x9A}}

	// Windows IPolicyConfig (standard undocumented interface used by SoundSwitch/EarTrumpet/NirCmd)
	clsidPolicyConfig = GUID{0x870af99c, 0x171d, 0x4f9e, [8]byte{0xaf, 0x0d, 0xe6, 0x3d, 0xf4, 0x0c, 0x2b, 0xc9}}
	iidPolicyConfig   = GUID{0xf8679f50, 0x850a, 0x41cf, [8]byte{0x9c, 0x72, 0x43, 0x0f, 0x29, 0x02, 0x90, 0xc8}}

	pkeyFriendlyName = propKey{GUID{0xa45c254e, 0xdf1c, 0x4efd, [8]byte{0x80, 0x20, 0x67, 0xd1, 0x46, 0xa8, 0x50, 0xe0}}, 14}

	ole32            = syscall.NewLazyDLL("ole32.dll")
	procCoInitEx     = ole32.NewProc("CoInitializeEx")
	procCoUninit     = ole32.NewProc("CoUninitialize")
	procCoCreateInst = ole32.NewProc("CoCreateInstance")
	procCoTaskFree   = ole32.NewProc("CoTaskMemFree")

	kernel32                 = syscall.NewLazyDLL("kernel32.dll")
	procSetConsoleCtrlHandle = kernel32.NewProc("SetConsoleCtrlHandler")
	procGetCurrentProcess    = kernel32.NewProc("GetCurrentProcess")
	procSetPriorityClass     = kernel32.NewProc("SetPriorityClass")

	winmm               = syscall.NewLazyDLL("winmm.dll")
	procTimeBeginPeriod = winmm.NewProc("timeBeginPeriod")
	procTimeEndPeriod   = winmm.NewProc("timeEndPeriod")
)

const (
	highPriorityClass          = 0x00000080
	clsctxAll                  = 23
	audclntShareModeShared     = 0
	audclntStreamFlagsLoopback = 0x00020000
	audclntBufferFlagsSilent   = 0x2
	audclntEDeviceInvalidated  = 0x88890004
	waveFormatIEEEFloat        = 3
	waveFormatExtensible       = 0xFFFE
)

type comObj struct {
	vtbl *uintptr
}

func (o *comObj) fn(idx uintptr) uintptr {
	return *(*uintptr)(unsafe.Pointer(uintptr(unsafe.Pointer(o.vtbl)) + idx*unsafe.Sizeof(uintptr(0))))
}

func (o *comObj) release() {
	if o != nil {
		_, _, _ = syscall.SyscallN(o.fn(2), uintptr(unsafe.Pointer(o)))
	}
}

type waveFormatEx struct {
	FormatTag      uint16
	Channels       uint16
	SamplesPerSec  uint32
	AvgBytesPerSec uint32
	BlockAlign     uint16
	BitsPerSample  uint16
	Size           uint16
}

func getDeviceID(dev *comObj) string {
	var ptr uintptr
	hr, _, _ := syscall.SyscallN(dev.fn(5), uintptr(unsafe.Pointer(dev)), uintptr(unsafe.Pointer(&ptr)))
	if int32(hr) < 0 || ptr == 0 {
		return ""
	}
	defer procCoTaskFree.Call(ptr)
	return syscall.UTF16ToString((*[256]uint16)(unsafe.Pointer(ptr))[:])
}

func getDeviceName(dev *comObj) string {
	var store *comObj
	hr, _, _ := syscall.SyscallN(dev.fn(4), uintptr(unsafe.Pointer(dev)), 0, uintptr(unsafe.Pointer(&store)))
	if int32(hr) < 0 || store == nil {
		return "(unknown)"
	}
	defer store.release()
	var pv propVariant
	hr, _, _ = syscall.SyscallN(store.fn(5), uintptr(unsafe.Pointer(store)), uintptr(unsafe.Pointer(&pkeyFriendlyName)), uintptr(unsafe.Pointer(&pv)))
	if int32(hr) < 0 || pv.ptr == 0 {
		return "(unnamed)"
	}
	return syscall.UTF16ToString((*[256]uint16)(unsafe.Pointer(pv.ptr))[:])
}

func getDeviceVolMute(dev *comObj) (volPct int, muted bool) {
	var vol *comObj
	hr, _, _ := syscall.SyscallN(dev.fn(3), uintptr(unsafe.Pointer(dev)), uintptr(unsafe.Pointer(&iidIAudioEndpointVolume)), clsctxAll, 0, uintptr(unsafe.Pointer(&vol)))
	if int32(hr) < 0 || vol == nil {
		return -1, false
	}
	defer vol.release()
	var scalar float32
	var m int32
	_, _, _ = syscall.SyscallN(vol.fn(9), uintptr(unsafe.Pointer(vol)), uintptr(unsafe.Pointer(&scalar)))
	_, _, _ = syscall.SyscallN(vol.fn(15), uintptr(unsafe.Pointer(vol)), uintptr(unsafe.Pointer(&m)))
	return int(math.Round(float64(scalar) * 100)), m != 0
}

func setDefaultPlaybackDevice(devID string) bool {
	if devID == "" {
		return false
	}
	var pc *comObj
	hr, _, _ := procCoCreateInst.Call(
		uintptr(unsafe.Pointer(&clsidPolicyConfig)),
		0,
		clsctxAll,
		uintptr(unsafe.Pointer(&iidPolicyConfig)),
		uintptr(unsafe.Pointer(&pc)),
	)
	if int32(hr) < 0 || pc == nil {
		return false
	}
	defer pc.release()
	wID, err := syscall.UTF16PtrFromString(devID)
	if err != nil {
		return false
	}
	// IPolicyConfig::SetDefaultEndpoint is vtable index 13; set for Console (0), Multimedia (1), Communications (2)
	ok := false
	for role := uintptr(0); role <= 2; role++ {
		hr, _, _ = syscall.SyscallN(pc.fn(13), uintptr(unsafe.Pointer(pc)), uintptr(unsafe.Pointer(wID)), role)
		if int32(hr) >= 0 {
			ok = true
		}
	}
	return ok
}

// findVirtualSink looks for a silent virtual playback device (like Steam Streaming Speakers or VB-Cable)
// so laptop speakers stay 100% silent while full-volume audio streams to the Yandex Station!
func findVirtualSink() (origID, origName, virtID, virtName string) {
	var enum *comObj
	hr, _, _ := procCoCreateInst.Call(
		uintptr(unsafe.Pointer(&clsidMMDeviceEnumerator)),
		0,
		clsctxAll,
		uintptr(unsafe.Pointer(&iidIMMDeviceEnumerator)),
		uintptr(unsafe.Pointer(&enum)),
	)
	if int32(hr) < 0 || enum == nil {
		return
	}
	defer enum.release()

	var defDev *comObj
	hr, _, _ = syscall.SyscallN(enum.fn(4), uintptr(unsafe.Pointer(enum)), 0, 0, uintptr(unsafe.Pointer(&defDev)))
	if int32(hr) >= 0 && defDev != nil {
		origID = getDeviceID(defDev)
		origName = getDeviceName(defDev)
		defDev.release()
	}

	var col *comObj
	hr, _, _ = syscall.SyscallN(enum.fn(3), uintptr(unsafe.Pointer(enum)), 0, 1, uintptr(unsafe.Pointer(&col)))
	if int32(hr) < 0 || col == nil {
		return
	}
	defer col.release()

	var count uint32
	_, _, _ = syscall.SyscallN(col.fn(3), uintptr(unsafe.Pointer(col)), uintptr(unsafe.Pointer(&count)))
	for i := uint32(0); i < count; i++ {
		var d *comObj
		_, _, _ = syscall.SyscallN(col.fn(4), uintptr(unsafe.Pointer(col)), uintptr(i), uintptr(unsafe.Pointer(&d)))
		if d == nil {
			continue
		}
		name := getDeviceName(d)
		low := strings.ToLower(name)
		if strings.Contains(low, "steam streaming speakers") || strings.Contains(low, "vb-audio") || strings.Contains(low, "cable input") {
			virtID = getDeviceID(d)
			virtName = name
			d.release()
			break
		}
		d.release()
	}
	return
}

type packetSender struct {
	conn      *net.UDPConn
	seq       uint32
	buf       []byte
	inPeak    float64
	outPeak   float64
	autoGain  bool
	fixedGain float64
	gain      float64
	rmsAcc    float64
	rmsCount  int
}

func newPacketSender(addr string, autoGain bool, fixedGain float64) (*packetSender, error) {
	uaddr, err := net.ResolveUDPAddr("udp", addr)
	if err != nil {
		return nil, err
	}
	conn, err := net.DialUDP("udp", nil, uaddr)
	if err != nil {
		return nil, err
	}
	_ = conn.SetWriteBuffer(32768)
	// Mark UDP packets as DSCP EF (0xB8 = WMM AC_VO Voice priority) so router prioritizes audio ahead of traffic!
	if rc, rerr := conn.SyscallConn(); rerr == nil {
		_ = rc.Control(func(fd uintptr) {
			const ipTOS = 3
			_ = syscall.SetsockoptInt(syscall.Handle(fd), syscall.IPPROTO_IP, ipTOS, 0xB8)
		})
	}
	if fixedGain <= 0 {
		fixedGain = 1.0
	}
	return &packetSender{
		conn:      conn,
		buf:       make([]byte, 0, 4096),
		autoGain:  autoGain,
		fixedGain: fixedGain,
		gain:      fixedGain,
	}, nil
}

// transparentLimit is 100% bit-accurate linear (y = x, 0% THD, flat frequency response) for |x| <= 0.96,
// and only gently rounds extreme peaks > 0.96 to prevent harsh int16 digital clipping.
func transparentLimit(x float64) float64 {
	const knee = 0.96
	const head = 1.0 - knee
	if x > knee {
		return knee + head*math.Tanh((x-knee)/head)
	}
	if x < -knee {
		return -knee - head*math.Tanh((-x-knee)/head)
	}
	return x
}

func (ps *packetSender) pushSample(l, r float64) {
	al := math.Abs(l)
	ar := math.Abs(r)
	cur := al
	if ar > cur {
		cur = ar
	}
	if cur > ps.inPeak {
		ps.inPeak = cur
	}
	if ps.autoGain {
		// Slow broadcast RMS leveler (updates every 200ms over real RMS energy — NEVER pumps on bass beats!)
		ps.rmsAcc += 0.5 * (l*l + r*r)
		ps.rmsCount++
		if ps.rmsCount >= 9600 { // 200ms @ 48kHz
			rms := math.Sqrt(ps.rmsAcc / float64(ps.rmsCount))
			ps.rmsAcc = 0
			ps.rmsCount = 0
			if rms > 0.002 {
				desired := 0.22 / rms
				if desired < 1.0 {
					desired = 1.0
				} else if desired > 8.0 {
					desired = 8.0
				}
				if desired < ps.gain {
					ps.gain = ps.gain*0.75 + desired*0.25 // gentle ducking if track gets louder
				} else {
					ps.gain = ps.gain*0.92 + desired*0.08 // very slow ~2.5s release
				}
			}
		}
	}
	g := ps.fixedGain
	if ps.autoGain {
		g = ps.gain
	}
	ol := transparentLimit(l * g)
	or := transparentLimit(r * g)
	if a := math.Max(math.Abs(ol), math.Abs(or)); a > ps.outPeak {
		ps.outPeak = a
	}
	il := int16(math.Round(ol * 32767.0))
	ir := int16(math.Round(or * 32767.0))
	var s [4]byte
	binary.LittleEndian.PutUint16(s[0:2], uint16(il))
	binary.LittleEndian.PutUint16(s[2:4], uint16(ir))
	ps.buf = append(ps.buf, s[:]...)
	if len(ps.buf) >= 960 {
		var pkt [968]byte
		copy(pkt[0:4], "KAST")
		binary.LittleEndian.PutUint32(pkt[4:8], ps.seq)
		copy(pkt[8:968], ps.buf[:960])
		ps.seq++
		_, _ = ps.conn.Write(pkt[:])
		remaining := copy(ps.buf, ps.buf[960:])
		ps.buf = ps.buf[:remaining]
	}
}

func checkKatyaAt(ip string, timeout time.Duration) (int, bool) {
	client := &http.Client{Timeout: timeout}
	resp, err := client.Get(fmt.Sprintf("http://%s:8088/api/status", ip))
	if err != nil {
		return 0, false
	}
	defer resp.Body.Close()
	var st struct {
		Version string `json:"version"`
		Volume  int    `json:"volume"`
	}
	if json.NewDecoder(resp.Body).Decode(&st) == nil && strings.Contains(st.Version, "Katya") {
		return st.Volume, true
	}
	return 0, false
}

func discoverKatyaIP(preferred string) (string, int) {
	if preferred != "" && preferred != "auto" {
		if vol, ok := checkKatyaAt(preferred, 1200*time.Millisecond); ok {
			return preferred, vol
		}
		fmt.Printf("Station not responding at %s:8088, auto-scanning local LAN...\n", preferred)
	}
	var prefixes []string
	if ifaces, err := net.Interfaces(); err == nil {
		for _, ifc := range ifaces {
			if (ifc.Flags&net.FlagUp) == 0 || (ifc.Flags&net.FlagLoopback) != 0 {
				continue
			}
			addrs, _ := ifc.Addrs()
			for _, a := range addrs {
				if ipnet, ok := a.(*net.IPNet); ok {
					ip4 := ipnet.IP.To4()
					if ip4 != nil && ip4[0] == 192 && ip4[1] == 168 {
						prefixes = append(prefixes, fmt.Sprintf("%d.%d.%d.", ip4[0], ip4[1], ip4[2]))
					}
				}
			}
		}
	}
	var (
		foundIP  string
		foundVol int
		mu       sync.Mutex
		wg       sync.WaitGroup
	)
	for _, pfx := range prefixes {
		for i := 1; i <= 254; i++ {
			cand := fmt.Sprintf("%s%d", pfx, i)
			wg.Add(1)
			go func(ip string) {
				defer wg.Done()
				conn, err := net.DialTimeout("tcp", ip+":8088", 400*time.Millisecond)
				if err != nil {
					return
				}
				conn.Close()
				if vol, ok := checkKatyaAt(ip, 800*time.Millisecond); ok {
					mu.Lock()
					if foundIP == "" {
						foundIP = ip
						foundVol = vol
					}
					mu.Unlock()
				}
			}(cand)
		}
	}
	wg.Wait()
	if foundIP != "" {
		return foundIP, foundVol
	}
	return preferred, -1
}

func sendTestChord(ps *packetSender) {
	fmt.Println("Sending 0.6s stereo test chord (440Hz + 554Hz + 659Hz) to Station Lite...")
	const total = 48000 * 6 / 10
	for i := 0; i < total; i++ {
		t := float64(i) / 48000.0
		env := math.Sin(math.Pi * float64(i) / float64(total))
		l := 0.22 * env * (math.Sin(2*math.Pi*440*t) + 0.7*math.Sin(2*math.Pi*554.37*t))
		r := 0.22 * env * (math.Sin(2*math.Pi*554.37*t) + 0.7*math.Sin(2*math.Pi*659.25*t))
		ps.pushSample(l, r)
		if i%240 == 0 {
			time.Sleep(4800 * time.Microsecond)
		}
	}
	fmt.Printf("Done! Sent %d UDP packets.\n", ps.seq)
}

func levelBar(p float64) string {
	n := int(p * 12)
	if n > 12 {
		n = 12
	}
	return "[" + strings.Repeat("#", n) + strings.Repeat("-", 12-n) + "]"
}

func runCaptureSession(sender *packetSender, target string, sigCh <-chan os.Signal) (needRestart bool, exitNow bool) {
	var enumerator *comObj
	hr, _, _ := procCoCreateInst.Call(
		uintptr(unsafe.Pointer(&clsidMMDeviceEnumerator)),
		0,
		clsctxAll,
		uintptr(unsafe.Pointer(&iidIMMDeviceEnumerator)),
		uintptr(unsafe.Pointer(&enumerator)),
	)
	if int32(hr) < 0 || enumerator == nil {
		fmt.Fprintf(os.Stderr, "CoCreateInstance(MMDeviceEnumerator) failed: 0x%x\n", uint32(hr))
		return true, false
	}
	defer enumerator.release()

	var device *comObj
	hr, _, _ = syscall.SyscallN(enumerator.fn(4), uintptr(unsafe.Pointer(enumerator)), 0, 0, uintptr(unsafe.Pointer(&device)))
	if int32(hr) < 0 || device == nil {
		fmt.Fprintf(os.Stderr, "GetDefaultAudioEndpoint failed: 0x%x\n", uint32(hr))
		return true, false
	}
	defer device.release()

	devName := getDeviceName(device)
	volPct, isMuted := getDeviceVolMute(device)
	fmt.Printf("Capturing Windows device: %s (vol=%d%%, muted=%v)\n", devName, volPct, isMuted)
	if isMuted || volPct == 0 {
		fmt.Println("!!! ВНИМАНИЕ: Устройство Windows ЗАМЬЮЧЕНО или громкость 0% — WASAPI Loopback получает тишину!")
		fmt.Println("!!! Включите звук на этом устройстве (или используйте Steam Streaming Speakers).")
	}

	var audioClient *comObj
	hr, _, _ = syscall.SyscallN(device.fn(3),
		uintptr(unsafe.Pointer(device)),
		uintptr(unsafe.Pointer(&iidIAudioClient)),
		clsctxAll,
		0,
		uintptr(unsafe.Pointer(&audioClient)),
	)
	if int32(hr) < 0 || audioClient == nil {
		fmt.Fprintf(os.Stderr, "Activate(IAudioClient) failed: 0x%x\n", uint32(hr))
		return true, false
	}
	defer audioClient.release()

	var fmtPtr *waveFormatEx
	hr, _, _ = syscall.SyscallN(audioClient.fn(8), uintptr(unsafe.Pointer(audioClient)), uintptr(unsafe.Pointer(&fmtPtr)))
	if int32(hr) < 0 || fmtPtr == nil {
		fmt.Fprintf(os.Stderr, "GetMixFormat failed: 0x%x\n", uint32(hr))
		return true, false
	}
	defer procCoTaskFree.Call(uintptr(unsafe.Pointer(fmtPtr)))

	srcRate := int(fmtPtr.SamplesPerSec)
	srcCh := int(fmtPtr.Channels)
	srcBits := int(fmtPtr.BitsPerSample)
	isFloat := fmtPtr.FormatTag == waveFormatIEEEFloat
	if fmtPtr.FormatTag == waveFormatExtensible {
		subData1 := *(*uint32)(unsafe.Pointer(uintptr(unsafe.Pointer(fmtPtr)) + 24))
		isFloat = (subData1 == 3)
	}

	// 100ms internal WASAPI ring (zero added latency since we drain every 10ms packet immediately, prevents Windows glitches!)
	hr, _, _ = syscall.SyscallN(audioClient.fn(3),
		uintptr(unsafe.Pointer(audioClient)),
		audclntShareModeShared,
		audclntStreamFlagsLoopback,
		1000000,
		0,
		uintptr(unsafe.Pointer(fmtPtr)),
		0,
	)
	if int32(hr) < 0 {
		fmt.Fprintf(os.Stderr, "IAudioClient.Initialize failed: 0x%x\n", uint32(hr))
		return true, false
	}

	var capClient *comObj
	hr, _, _ = syscall.SyscallN(audioClient.fn(14),
		uintptr(unsafe.Pointer(audioClient)),
		uintptr(unsafe.Pointer(&iidIAudioCaptureClient)),
		uintptr(unsafe.Pointer(&capClient)),
	)
	if int32(hr) < 0 || capClient == nil {
		fmt.Fprintf(os.Stderr, "GetService(IAudioCaptureClient) failed: 0x%x\n", uint32(hr))
		return true, false
	}
	defer capClient.release()

	hr, _, _ = syscall.SyscallN(audioClient.fn(10), uintptr(unsafe.Pointer(audioClient)))
	if int32(hr) < 0 {
		fmt.Fprintf(os.Stderr, "IAudioClient.Start failed: 0x%x\n", uint32(hr))
		return true, false
	}
	defer syscall.SyscallN(audioClient.fn(11), uintptr(unsafe.Pointer(audioClient)))

	fmt.Printf("Streaming (%d Hz, %d ch, %d-bit float=%v) -> %s [HI-FI LINEAR, ZERO-PUMP, ~65ms, WMM Voice QoS]. Ctrl+C to stop.\n", srcRate, srcCh, srcBits, isFloat, target)

	// Async stats logger so Windows console stdout NEVER stalls real-time audio capture!
	stopLog := make(chan struct{})
	defer close(stopLog)
	var logMu sync.Mutex
	var logSilent bool
	go func() {
		tk := time.NewTicker(3 * time.Second)
		defer tk.Stop()
		for {
			select {
			case <-stopLog:
				return
			case <-tk.C:
				logMu.Lock()
				pkts := sender.seq
				inP := sender.inPeak
				outP := sender.outPeak
				g := sender.gain
				sil := logSilent
				sender.inPeak = 0
				sender.outPeak = 0
				logMu.Unlock()
				st := "LIVE"
				if sil {
					st = "silent"
				}
				fmt.Printf("[%s] -> %s | pkts=%d | in=%.3f x%.1f %s | %s\n",
					time.Now().Format("15:04:05"), target, pkts, inP, g, levelBar(outP), st)
			}
		}
	}()

	ratio := float64(srcRate) / 48000.0
	var phase float64
	var prevL, prevR float64
	var silentCount int

	for {
		select {
		case <-sigCh:
			fmt.Println("\nStopped.")
			return false, true
		default:
		}

		var pktFrames uint32
		hr, _, _ = syscall.SyscallN(capClient.fn(5), uintptr(unsafe.Pointer(capClient)), uintptr(unsafe.Pointer(&pktFrames)))
		if uint32(hr) == audclntEDeviceInvalidated {
			fmt.Println("\nWindows audio device changed! Reconnecting...")
			return true, false
		}
		if int32(hr) < 0 || pktFrames == 0 {
			time.Sleep(1 * time.Millisecond)
			continue
		}

		for pktFrames > 0 {
			var dataPtr uintptr
			var numFrames, flags uint32
			var devPos, qpcPos uint64
			hr, _, _ = syscall.SyscallN(capClient.fn(3),
				uintptr(unsafe.Pointer(capClient)),
				uintptr(unsafe.Pointer(&dataPtr)),
				uintptr(unsafe.Pointer(&numFrames)),
				uintptr(unsafe.Pointer(&flags)),
				uintptr(unsafe.Pointer(&devPos)),
				uintptr(unsafe.Pointer(&qpcPos)),
			)
			if uint32(hr) == audclntEDeviceInvalidated {
				fmt.Println("\nWindows audio device changed! Reconnecting...")
				return true, false
			}
			if int32(hr) < 0 {
				break
			}

			if numFrames > 0 {
				if (flags & audclntBufferFlagsSilent) != 0 {
					silentCount += int(numFrames)
					if silentCount < srcRate {
						for i := uint32(0); i < numFrames; i++ {
							if srcRate == 48000 {
								sender.pushSample(0, 0)
							}
						}
					}
				} else {
					silentCount = 0
					bytesPerSample := srcBits / 8
					frameBytes := srcCh * bytesPerSample
					raw := unsafe.Slice((*byte)(unsafe.Pointer(dataPtr)), int(numFrames)*frameBytes)

					readFrame := func(idx int) (float64, float64) {
						off := idx * frameBytes
						var l, r float64
						if isFloat && srcBits == 32 {
							l = float64(math.Float32frombits(binary.LittleEndian.Uint32(raw[off:])))
							if srcCh >= 2 {
								r = float64(math.Float32frombits(binary.LittleEndian.Uint32(raw[off+4:])))
							} else {
								r = l
							}
						} else if srcBits == 32 {
							l = float64(int32(binary.LittleEndian.Uint32(raw[off:]))) / 2147483648.0
							if srcCh >= 2 {
								r = float64(int32(binary.LittleEndian.Uint32(raw[off+4:]))) / 2147483648.0
							} else {
								r = l
							}
						} else if srcBits == 16 {
							l = float64(int16(binary.LittleEndian.Uint16(raw[off:]))) / 32768.0
							if srcCh >= 2 {
								r = float64(int16(binary.LittleEndian.Uint16(raw[off+2:]))) / 32768.0
							} else {
								r = l
							}
						}
						return l, r
					}

					if srcRate == 48000 {
						for i := 0; i < int(numFrames); i++ {
							l, r := readFrame(i)
							sender.pushSample(l, r)
						}
					} else {
						for i := 0; i < int(numFrames); i++ {
							l, r := readFrame(i)
							for phase < 1.0 {
								ol := prevL + (l-prevL)*phase
								or := prevR + (r-prevR)*phase
								sender.pushSample(ol, or)
								phase += ratio
							}
							phase -= 1.0
							prevL, prevR = l, r
						}
					}
				}
			}

			_, _, _ = syscall.SyscallN(capClient.fn(4), uintptr(unsafe.Pointer(capClient)), uintptr(numFrames))
			hr, _, _ = syscall.SyscallN(capClient.fn(5), uintptr(unsafe.Pointer(capClient)), uintptr(unsafe.Pointer(&pktFrames)))
			if int32(hr) < 0 {
				break
			}
		}

		logMu.Lock()
		logSilent = (silentCount >= srcRate)
		logMu.Unlock()
	}
}

func main() {
	ip := flag.String("ip", "192.168.0.4", "IP адрес Яндекс Станции (или 'auto' для автопоиска)")
	port := flag.Int("port", 17788, "UDP порт приёмника на Станции")
	testTone := flag.Bool("tone", false, "Отправить короткий тестовый аккорд и выйти")
	autoVirt := flag.Bool("virtual", false, "Опционально переключить вывод Windows на виртуальный Steam Streaming Speakers (по умолчанию ВЫКЛ)")
	autoGain := flag.Bool("autogain", false, "Медленный RMS автоуровень для тихих источников (по умолчанию ВЫКЛ — чистый линейный Hi-Fi без компрессии)")
	fixedGain := flag.Float64("gain", 1.0, "Статический коэффициент усиления (по умолчанию 1.0 — 100% линейный звук без искажений)")
	flag.Parse()

	stationIP, vol := discoverKatyaIP(*ip)
	if vol >= 0 {
		fmt.Printf("Connected to Katya Station at %s (speaker volume=%d%%)\n", stationIP, vol)
	} else {
		fmt.Printf("WARNING: Station web API not reachable at %s:8088 (sending UDP anyway)\n", stationIP)
	}

	target := fmt.Sprintf("%s:%d", stationIP, *port)
	sender, err := newPacketSender(target, *autoGain, *fixedGain)
	if err != nil {
		fmt.Fprintf(os.Stderr, "UDP dial error: %v\n", err)
		os.Exit(1)
	}
	defer sender.conn.Close()

	if *testTone {
		sendTestChord(sender)
		return
	}

	// Enable 1ms Windows scheduler resolution (instead of default 15.6ms!) + high process priority for ultra-low jitter
	_, _, _ = procTimeBeginPeriod.Call(1)
	defer procTimeEndPeriod.Call(1)
	if hProc, _, _ := procGetCurrentProcess.Call(); hProc != 0 {
		_, _, _ = procSetPriorityClass.Call(hProc, highPriorityClass)
	}

	hr, _, _ := procCoInitEx.Call(0, 0)
	if int32(hr) < 0 {
		fmt.Fprintf(os.Stderr, "CoInitializeEx failed: 0x%x\n", uint32(hr))
		os.Exit(1)
	}
	defer procCoUninit.Call()

	var restoreOnce sync.Once
	var origDevID, origDevName string
	restoreAudio := func() {
		restoreOnce.Do(func() {
			if origDevID != "" {
				setDefaultPlaybackDevice(origDevID)
				fmt.Printf("\nRestored Windows output -> %s\n", origDevName)
			}
		})
	}

	if *autoVirt {
		oID, oName, vID, vName := findVirtualSink()
		if vID != "" && vID != oID {
			if setDefaultPlaybackDevice(vID) {
				origDevID = oID
				origDevName = oName
				fmt.Printf("Auto-switched Windows output -> %s (laptop speakers silent!)\n", vName)
				fmt.Printf("(Will automatically restore -> %s on exit)\n", oName)
				time.Sleep(350 * time.Millisecond)
			}
		}
	}
	defer restoreAudio()

	sigCh := make(chan os.Signal, 2)
	signal.Notify(sigCh, os.Interrupt, syscall.SIGTERM)

	// Also restore original Windows output when user clicks [X] to close console window!
	cb := syscall.NewCallback(func(ctrlType uint32) uintptr {
		restoreAudio()
		select {
		case sigCh <- os.Interrupt:
		default:
		}
		time.Sleep(150 * time.Millisecond)
		return 0
	})
	_, _, _ = procSetConsoleCtrlHandle.Call(cb, 1)

	for {
		restart, exitNow := runCaptureSession(sender, target, sigCh)
		if exitNow || !restart {
			return
		}
		time.Sleep(1 * time.Second)
	}
}
