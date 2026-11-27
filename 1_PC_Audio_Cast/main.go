//go:build windows

package main

import (
	"encoding/binary"
	"flag"
	"fmt"
	"math"
	"net"
	"os"
	"os/signal"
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

var (
	clsidMMDeviceEnumerator = GUID{0xBCDE0395, 0xE52F, 0x467C, [8]byte{0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E}}
	iidIMMDeviceEnumerator  = GUID{0xA95664D2, 0x9614, 0x4F35, [8]byte{0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6}}
	iidIAudioClient         = GUID{0x1CB9AD4C, 0xDBFA, 0x4C32, [8]byte{0xB1, 0x78, 0xC2, 0xF5, 0x68, 0xA7, 0x03, 0xB2}}
	iidIAudioCaptureClient  = GUID{0xC8ADBD64, 0xE71E, 0x48A0, [8]byte{0xA4, 0xDE, 0x18, 0x5C, 0x39, 0x5C, 0xD3, 0x17}}

	ole32            = syscall.NewLazyDLL("ole32.dll")
	procCoInitEx     = ole32.NewProc("CoInitializeEx")
	procCoUninit     = ole32.NewProc("CoUninitialize")
	procCoCreateInst = ole32.NewProc("CoCreateInstance")
	procCoTaskFree   = ole32.NewProc("CoTaskMemFree")
)

const (
	clsctxAll                  = 23
	audclntShareModeShared     = 0
	audclntStreamFlagsLoopback = 0x00020000
	audclntBufferFlagsSilent   = 0x2
	waveFormatPCM              = 1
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

type waveFormatExtensibleStruct struct {
	Format          waveFormatEx
	ValidBits       uint16
	ChannelMask     uint32
	SubFormat       GUID
}

type packetSender struct {
	conn *net.UDPConn
	seq  uint32
	buf  []byte // accumulates 48kHz stereo S16_LE, flushes every 960 bytes (5ms = 240 frames)
}

func newPacketSender(addr string) (*packetSender, error) {
	uaddr, err := net.ResolveUDPAddr("udp", addr)
	if err != nil {
		return nil, err
	}
	conn, err := net.DialUDP("udp", nil, uaddr)
	if err != nil {
		return nil, err
	}
	_ = conn.SetWriteBuffer(65536)
	return &packetSender{conn: conn, buf: make([]byte, 0, 4096)}, nil
}

func (ps *packetSender) pushSample(l, r float64) {
	if l > 1.0 {
		l = 1.0
	} else if l < -1.0 {
		l = -1.0
	}
	if r > 1.0 {
		r = 1.0
	} else if r < -1.0 {
		r = -1.0
	}
	il := int16(l * 32000.0)
	ir := int16(r * 32000.0)
	var s [4]byte
	binary.LittleEndian.PutUint16(s[0:2], uint16(il))
	binary.LittleEndian.PutUint16(s[2:4], uint16(ir))
	ps.buf = append(ps.buf, s[:]...)
	if len(ps.buf) >= 960 { // 5ms @ 48kHz stereo S16_LE -> 968-byte single UDP packet (zero fragmentation!)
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

func sendTestChord(ps *packetSender) {
	fmt.Println("Sending 0.6s stereo test chord (440Hz + 554Hz + 659Hz) to Station Lite...")
	const total = 48000 * 6 / 10
	for i := 0; i < total; i++ {
		t := float64(i) / 48000.0
		env := math.Sin(math.Pi * float64(i) / float64(total))
		l := 0.20 * env * (math.Sin(2*math.Pi*440*t) + 0.7*math.Sin(2*math.Pi*554.37*t))
		r := 0.20 * env * (math.Sin(2*math.Pi*554.37*t) + 0.7*math.Sin(2*math.Pi*659.25*t))
		ps.pushSample(l, r)
		if i%240 == 0 {
			time.Sleep(4800 * time.Microsecond)
		}
	}
	fmt.Printf("Done! Sent %d UDP packets.\n", ps.seq)
}

func main() {
	ip := flag.String("ip", "192.168.137.139", "IP адрес Яндекс Станции")
	port := flag.Int("port", 17788, "UDP порт приёмника на Станции")
	testTone := flag.Bool("tone", false, "Отправить короткий тестовый аккорд и выйти")
	flag.Parse()

	target := fmt.Sprintf("%s:%d", *ip, *port)
	sender, err := newPacketSender(target)
	if err != nil {
		fmt.Fprintf(os.Stderr, "UDP dial error: %v\n", err)
		os.Exit(1)
	}
	defer sender.conn.Close()

	if *testTone {
		sendTestChord(sender)
		return
	}

	hr, _, _ := procCoInitEx.Call(0, 0) // COINIT_MULTITHREADED
	if int32(hr) < 0 {
		fmt.Fprintf(os.Stderr, "CoInitializeEx failed: 0x%x\n", uint32(hr))
		os.Exit(1)
	}
	defer procCoUninit.Call()

	var enumerator *comObj
	hr, _, _ = procCoCreateInst.Call(
		uintptr(unsafe.Pointer(&clsidMMDeviceEnumerator)),
		0,
		clsctxAll,
		uintptr(unsafe.Pointer(&iidIMMDeviceEnumerator)),
		uintptr(unsafe.Pointer(&enumerator)),
	)
	if int32(hr) < 0 || enumerator == nil {
		fmt.Fprintf(os.Stderr, "CoCreateInstance(MMDeviceEnumerator) failed: 0x%x\n", uint32(hr))
		os.Exit(1)
	}
	defer enumerator.release()

	var device *comObj
	hr, _, _ = syscall.SyscallN(enumerator.fn(4), uintptr(unsafe.Pointer(enumerator)), 0, 0, uintptr(unsafe.Pointer(&device)))
	if int32(hr) < 0 || device == nil {
		fmt.Fprintf(os.Stderr, "GetDefaultAudioEndpoint failed: 0x%x\n", uint32(hr))
		os.Exit(1)
	}
	defer device.release()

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
		os.Exit(1)
	}
	defer audioClient.release()

	var fmtPtr *waveFormatEx
	hr, _, _ = syscall.SyscallN(audioClient.fn(8), uintptr(unsafe.Pointer(audioClient)), uintptr(unsafe.Pointer(&fmtPtr)))
	if int32(hr) < 0 || fmtPtr == nil {
		fmt.Fprintf(os.Stderr, "GetMixFormat failed: 0x%x\n", uint32(hr))
		os.Exit(1)
	}
	defer procCoTaskFree.Call(uintptr(unsafe.Pointer(fmtPtr)))

	srcRate := int(fmtPtr.SamplesPerSec)
	srcCh := int(fmtPtr.Channels)
	srcBits := int(fmtPtr.BitsPerSample)
	isFloat := fmtPtr.FormatTag == waveFormatIEEEFloat
	if fmtPtr.FormatTag == waveFormatExtensible {
		// WAVEFORMATEXTENSIBLE is packed in Windows C ABI: SubFormat.Data1 sits at exact byte offset 24
		subData1 := *(*uint32)(unsafe.Pointer(uintptr(unsafe.Pointer(fmtPtr)) + 24))
		isFloat = (subData1 == 3)
	}

	// 20ms WASAPI loopback buffer (200,000 * 100ns units)
	hr, _, _ = syscall.SyscallN(audioClient.fn(3),
		uintptr(unsafe.Pointer(audioClient)),
		audclntShareModeShared,
		audclntStreamFlagsLoopback,
		200000,
		0,
		uintptr(unsafe.Pointer(fmtPtr)),
		0,
	)
	if int32(hr) < 0 {
		fmt.Fprintf(os.Stderr, "IAudioClient.Initialize failed: 0x%x\n", uint32(hr))
		os.Exit(1)
	}

	var capClient *comObj
	hr, _, _ = syscall.SyscallN(audioClient.fn(14),
		uintptr(unsafe.Pointer(audioClient)),
		uintptr(unsafe.Pointer(&iidIAudioCaptureClient)),
		uintptr(unsafe.Pointer(&capClient)),
	)
	if int32(hr) < 0 || capClient == nil {
		fmt.Fprintf(os.Stderr, "GetService(IAudioCaptureClient) failed: 0x%x\n", uint32(hr))
		os.Exit(1)
	}
	defer capClient.release()

	hr, _, _ = syscall.SyscallN(audioClient.fn(10), uintptr(unsafe.Pointer(audioClient)))
	if int32(hr) < 0 {
		fmt.Fprintf(os.Stderr, "IAudioClient.Start failed: 0x%x\n", uint32(hr))
		os.Exit(1)
	}
	defer syscall.SyscallN(audioClient.fn(11), uintptr(unsafe.Pointer(audioClient)))

	fmt.Printf("Katya Cast ACTIVE! Windows WASAPI (%d Hz, %d ch, %d-bit float=%v) -> Station %s (48kHz stereo, ~25ms latency)\n",
		srcRate, srcCh, srcBits, isFloat, target)
	fmt.Println("Press Ctrl+C to stop streaming.")

	sigCh := make(chan os.Signal, 1)
	signal.Notify(sigCh, os.Interrupt, syscall.SIGTERM)

	ratio := float64(srcRate) / 48000.0
	var phase float64
	var prevL, prevR float64
	lastLog := time.Now()
	var silentCount int

	for {
		select {
		case <-sigCh:
			fmt.Println("\nStopped.")
			return
		default:
		}

		var pktFrames uint32
		hr, _, _ = syscall.SyscallN(capClient.fn(5), uintptr(unsafe.Pointer(capClient)), uintptr(unsafe.Pointer(&pktFrames)))
		if int32(hr) < 0 || pktFrames == 0 {
			time.Sleep(3 * time.Millisecond)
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
			if int32(hr) < 0 {
				break
			}

			if numFrames > 0 {
				if (flags & audclntBufferFlagsSilent) != 0 {
					silentCount += int(numFrames)
					// Skip sending once silent > 1s so Station closes aplay cleanly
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

		if time.Since(lastLog) >= 5*time.Second {
			lastLog = time.Now()
			fmt.Printf("\rStreaming -> %s | packets=%d | silent=%v   ", target, sender.seq, silentCount >= srcRate)
		}
	}
}
