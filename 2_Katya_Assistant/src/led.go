package main

import (
	"fmt"
	"math"
	"os"
	"strings"
	"sync"
	"time"
)

type LEDMode int

const (
	LEDOff LEDMode = iota
	LEDListening
	LEDThinking
	LEDSpeaking
)

type LEDController struct {
	mu           sync.Mutex
	mode         LEDMode
	owned        bool
	savedTrigger [9]string
	yieldCheck   func() bool
}

func newLEDController(yieldCheck func() bool) *LEDController {
	c := &LEDController{mode: LEDOff, yieldCheck: yieldCheck}
	// Ensure stock Alice trigger is active at boot in case a previous run left it detached
	c.restoreStockTriggers()
	go c.loop()
	return c
}

func (c *LEDController) Set(m LEDMode) {
	c.mu.Lock()
	c.mode = m
	c.mu.Unlock()
}

var ledColors = [3]string{"red", "green", "blue"}

func ledTriggerPath(color string, idx int) string {
	return fmt.Sprintf("/sys/class/leds/micro:%s:ring%d/trigger", color, idx)
}

func ledBrightnessPath(color string, idx int) string {
	return fmt.Sprintf("/sys/class/leds/micro:%s:ring%d/brightness", color, idx)
}

func readActiveTrigger(path string) string {
	b, err := os.ReadFile(path)
	if err != nil {
		return "led_ring_fb"
	}
	s := string(b)
	if a := strings.IndexByte(s, '['); a >= 0 {
		if z := strings.IndexByte(s[a+1:], ']'); z >= 0 {
			trig := s[a+1 : a+1+z]
			if trig != "" && trig != "none" {
				return trig
			}
		}
	}
	return "led_ring_fb"
}

func (c *LEDController) claim() {
	if c.owned {
		return
	}
	slot := 0
	for i := 1; i <= 3; i++ {
		for _, col := range ledColors {
			tp := ledTriggerPath(col, i)
			c.savedTrigger[slot] = readActiveTrigger(tp)
			_ = os.WriteFile(tp, []byte("none"), 0644)
			slot++
		}
	}
	c.owned = true
}

func (c *LEDController) release(clearBrightness bool) {
	if !c.owned {
		return
	}
	if clearBrightness {
		setAllLEDs(0, 0, 0)
	}
	// CRITICAL Lite 1 rule: restore kernel trigger AFTER final brightness write so Alice's animations work!
	slot := 0
	for i := 1; i <= 3; i++ {
		for _, col := range ledColors {
			trig := c.savedTrigger[slot]
			if trig == "" || trig == "none" {
				trig = "led_ring_fb"
			}
			_ = os.WriteFile(ledTriggerPath(col, i), []byte(trig), 0644)
			slot++
		}
	}
	c.owned = false
}

func (c *LEDController) restoreStockTriggers() {
	for i := 1; i <= 3; i++ {
		for _, col := range ledColors {
			_ = os.WriteFile(ledTriggerPath(col, i), []byte("led_ring_fb"), 0644)
		}
	}
}

func writeLED(color string, idx int, val int) {
	if val < 0 {
		val = 0
	} else if val > 255 {
		val = 255
	}
	_ = os.WriteFile(ledBrightnessPath(color, idx), []byte(fmt.Sprintf("%d", val)), 0644)
}

func setRingLED(idx, r, g, b int) {
	writeLED("red", idx, r)
	writeLED("green", idx, g)
	writeLED("blue", idx, b)
}

func setAllLEDs(r, g, b int) {
	for i := 1; i <= 3; i++ {
		setRingLED(i, r, g, b)
	}
}

// Smooth 25 FPS native-style animations with safe trigger restore and instant Alice yield.
func (c *LEDController) loop() {
	var tick float64
	for {
		c.mu.Lock()
		m := c.mode
		c.mu.Unlock()

		// Yield immediately to native Alice without zeroing her animation!
		if c.yieldCheck != nil && c.yieldCheck() {
			if c.owned {
				c.release(false)
			}
			time.Sleep(50 * time.Millisecond)
			continue
		}

		if m == LEDOff {
			if c.owned {
				c.release(true)
			}
			time.Sleep(50 * time.Millisecond)
			continue
		}

		if !c.owned {
			c.claim()
		}
		tick += 0.12

		switch m {
		case LEDListening:
			p := 0.55 + 0.45*math.Sin(tick)
			setAllLEDs(0, int(115*p), int(95*p))
			time.Sleep(40 * time.Millisecond)

		case LEDThinking:
			for i := 1; i <= 3; i++ {
				phase := tick*1.6 - float64(i-1)*(2.0*math.Pi/3.0)
				w := 0.35 + 0.65*(0.5+0.5*math.Sin(phase))
				setRingLED(i, int(35*w), int(55*w), int(125*w))
			}
			time.Sleep(40 * time.Millisecond)

		case LEDSpeaking:
			p := 0.65 + 0.35*math.Sin(tick*1.3)
			setAllLEDs(int(105*p), int(20*p), int(120*p))
			time.Sleep(40 * time.Millisecond)
		}
	}
}
