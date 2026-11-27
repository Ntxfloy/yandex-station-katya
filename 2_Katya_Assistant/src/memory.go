package main

import (
	"encoding/json"
	"os"
	"strings"
	"sync"
)

type MemoryStore struct {
	mu    sync.RWMutex
	path  string
	Facts []string `json:"facts"`
}

func newMemoryStore(path string) *MemoryStore {
	m := &MemoryStore{path: path}
	if b, err := os.ReadFile(path); err == nil {
		_ = json.Unmarshal(b, m)
	}
	return m
}

func (m *MemoryStore) saveLocked() {
	b, err := json.MarshalIndent(m, "", "  ")
	if err != nil {
		return
	}
	_ = os.WriteFile(m.path+".tmp", b, 0644)
	_ = os.Rename(m.path+".tmp", m.path)
}

func (m *MemoryStore) Add(fact string) string {
	fact = strings.TrimSpace(fact)
	if fact == "" {
		return "Пустой факт."
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	low := strings.ToLower(fact)
	for _, f := range m.Facts {
		if strings.ToLower(f) == low {
			return "Я это уже помню."
		}
	}
	m.Facts = append(m.Facts, fact)
	if len(m.Facts) > 50 {
		m.Facts = m.Facts[len(m.Facts)-50:]
	}
	m.saveLocked()
	return "Запомнила: " + fact
}

func (m *MemoryStore) Forget(keyword string) string {
	kw := strings.ToLower(strings.TrimSpace(keyword))
	if kw == "" {
		return "Не указано, что забыть."
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	kept := make([]string, 0, len(m.Facts))
	removed := 0
	for _, f := range m.Facts {
		if strings.Contains(strings.ToLower(f), kw) {
			removed++
			continue
		}
		kept = append(kept, f)
	}
	m.Facts = kept
	m.saveLocked()
	if removed == 0 {
		return "Ничего подходящего в памяти не нашла."
	}
	return "Забыла."
}

func (m *MemoryStore) List() []string {
	m.mu.RLock()
	defer m.mu.RUnlock()
	out := make([]string, len(m.Facts))
	copy(out, m.Facts)
	return out
}

func (m *MemoryStore) SetAll(facts []string) {
	m.mu.Lock()
	defer m.mu.Unlock()
	cleaned := make([]string, 0, len(facts))
	for _, f := range facts {
		if s := strings.TrimSpace(f); s != "" {
			cleaned = append(cleaned, s)
		}
	}
	m.Facts = cleaned
	m.saveLocked()
}

func (m *MemoryStore) PromptSuffix() string {
	facts := m.List()
	if len(facts) == 0 {
		return ""
	}
	return "\n\nДолговременная память о пользователе:\n- " + strings.Join(facts, "\n- ")
}
