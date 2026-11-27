package main

import (
	"encoding/binary"
	"math"
	"sort"
)

// detectWhisper analyzes 16 kHz mono S16_LE PCM using zero-crossing rate,
// autocorrelation periodicity, and voiced frame fraction (calibrated from quasar-bridge).
// Returns (isWhisper, zcr, periodicity, voicedFraction).
func detectWhisper(pcmBytes []byte) (bool, float64, float64, float64) {
	nSamples := len(pcmBytes) / 2
	if nSamples < 8000 { // need at least 0.5s of audio
		return false, 0, 0, 0
	}
	if nSamples > 16000*8 {
		nSamples = 16000 * 8
	}
	pcm := make([]float32, nSamples)
	for i := 0; i < nSamples; i++ {
		pcm[i] = float32(int16(binary.LittleEndian.Uint16(pcmBytes[i*2:]))) / 32768.0
	}

	var energies []float64
	peak := 0.0
	for i := 0; i+400 <= len(pcm); i += 160 {
		e := 0.0
		for _, v := range pcm[i : i+400] {
			e += float64(v) * float64(v)
		}
		e = math.Sqrt(e / 400.0)
		energies = append(energies, e)
		if e > peak {
			peak = e
		}
	}
	if peak < 1e-4 {
		return false, 0, 0, 0
	}

	var zcrs, corrs []float64
	voiced := 0
	for fi, rms := range energies {
		if rms < peak*0.12 {
			continue
		}
		f := pcm[fi*160 : fi*160+400]
		mean := 0.0
		z := 0
		for i, v := range f {
			mean += float64(v)
			if i > 0 && (v >= 0) != (f[i-1] >= 0) {
				z++
			}
		}
		mean /= 400.0
		var a [400]float64
		den := 0.0
		for i, v := range f {
			a[i] = float64(v) - mean
			den += a[i] * a[i]
		}
		best := 0.0
		for lag := 40; lag <= 200; lag++ {
			c := 0.0
			for i := lag; i < 400; i++ {
				c += a[i] * a[i-lag]
			}
			if den > 0 && c/den > best {
				best = c / den
			}
		}
		zcrs = append(zcrs, float64(z)/400.0)
		corrs = append(corrs, best)
		if best > 0.45 {
			voiced++
		}
	}
	if len(zcrs) < 30 {
		return false, 0, 0, 0
	}
	sort.Float64s(zcrs)
	sort.Float64s(corrs)
	medZCR := zcrs[len(zcrs)/2]
	medCorr := corrs[len(corrs)/2]
	voicedFrac := float64(voiced) / float64(len(zcrs))
	isWhisper := medZCR > 0.22 && medCorr < 0.30 && voicedFrac < 0.18
	return isWhisper, medZCR, medCorr, voicedFrac
}
