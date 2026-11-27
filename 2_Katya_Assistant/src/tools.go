package main

import (
	"bytes"
	"encoding/json"
	"fmt"
	"io"
	"log"
	"net/http"
	"net/url"
	"os/exec"
	"regexp"
	"strconv"
	"strings"
	"time"
)

var (
	scriptStyleRe = regexp.MustCompile(`(?is)<(script|style|noscript|svg|header|footer|nav)[^>]*>.*?</(script|style|noscript|svg|header|footer|nav)>`)
	htmlTagRe     = regexp.MustCompile(`<[^>]+>`)
	spaceRe       = regexp.MustCompile(`\s+`)
)

func getKatyaTools(mcp *MCPManager) []map[string]any {
	hasMCPSearch := mcp != nil && mcp.HasSearchTool()
	base := []map[string]any{
		{
			"type": "function",
			"function": map[string]any{
				"name":        "get_weather",
				"description": "Получить актуальную погоду и прогноз на сегодня/завтра в любом городе мира.",
				"parameters": map[string]any{
					"type": "object",
					"properties": map[string]any{
						"city": map[string]any{"type": "string", "description": "Название города, например Kazan, Moscow"},
					},
					"required": []string{"city"},
				},
			},
		},
	}
	// Only expose legacy built-in DuckDuckGo search if no real MCP search server is connected!
	if !hasMCPSearch {
		base = append(base,
			map[string]any{
				"type": "function",
				"function": map[string]any{
					"name":        "web_search",
					"description": "Поиск в интернете (возвращает заголовки, URL и сниппеты). Для глубокого изучения открой лучшую ссылку через fetch_webpage.",
					"parameters": map[string]any{
						"type": "object",
						"properties": map[string]any{
							"query": map[string]any{"type": "string", "description": "Поисковый запрос"},
						},
						"required": []string{"query"},
					},
				},
			},
			map[string]any{
				"type": "function",
				"function": map[string]any{
					"name":        "fetch_webpage",
					"description": "Открыть веб-страницу по URL из web_search и прочитать её текст (до 3500 символов).",
					"parameters": map[string]any{
						"type": "object",
						"properties": map[string]any{
							"url": map[string]any{"type": "string", "description": "HTTP/HTTPS URL страницы"},
						},
						"required": []string{"url"},
					},
				},
			},
		)
	}
	base = append(base, []map[string]any{
		{
			"type": "function",
			"function": map[string]any{
				"name":        "get_currency_rates",
				"description": "Получить официальные курсы валют ЦБ РФ (USD, EUR, CNY, GBP, TRY) к рублю.",
				"parameters": map[string]any{"type": "object", "properties": map[string]any{}},
			},
		},
		{
			"type": "function",
			"function": map[string]any{
				"name":        "get_current_time",
				"description": "Узнать точное текущее время и дату.",
				"parameters": map[string]any{"type": "object", "properties": map[string]any{}},
			},
		},
		{
			"type": "function",
			"function": map[string]any{
				"name":        "set_volume",
				"description": "Установить нативную громкость колонки с синхронизацией LED-кольца (percent 0..100 или delta +15/-15).",
				"parameters": map[string]any{
					"type": "object",
					"properties": map[string]any{
						"percent": map[string]any{"type": "integer", "description": "Абсолютная громкость 0..100 (если сказали 'на 5' -> 50)"},
						"delta":   map[string]any{"type": "integer", "description": "Изменение громкости, например +15 или -15"},
					},
				},
			},
		},
		{
			"type": "function",
			"function": map[string]any{
				"name":        "set_timer",
				"description": "Поставить таймер на указанное число секунд.",
				"parameters": map[string]any{
					"type": "object",
					"properties": map[string]any{
						"seconds": map[string]any{"type": "integer", "description": "Секунды"},
						"label":   map[string]any{"type": "string", "description": "Название таймера"},
					},
					"required": []string{"seconds"},
				},
			},
		},
		{
			"type": "function",
			"function": map[string]any{
				"name":        "control_media",
				"description": "Управление музыкой на колонке: pause, play, next, prev.",
				"parameters": map[string]any{
					"type": "object",
					"properties": map[string]any{
						"action": map[string]any{"type": "string", "enum": []string{"pause", "play", "next", "prev"}},
					},
					"required": []string{"action"},
				},
			},
		},
		{
			"type": "function",
			"function": map[string]any{
				"name":        "delegate_to_station",
				"description": "Передать команду во встроенную систему колонки для Яндекс Музыки ('включи мою волну', 'включи джаз'), радио, умного дома ('включи свет') или будильника.",
				"parameters": map[string]any{
					"type": "object",
					"properties": map[string]any{
						"command": map[string]any{"type": "string", "description": "Текст команды для колонки"},
					},
					"required": []string{"command"},
				},
			},
		},
		{
			"type": "function",
			"function": map[string]any{
				"name":        "remember_fact",
				"description": "Запомнить важный факт о пользователе надолго (сохраняется на флеш между перезагрузками).",
				"parameters": map[string]any{
					"type": "object",
					"properties": map[string]any{
						"fact": map[string]any{"type": "string", "description": "Короткий факт для запоминания"},
					},
					"required": []string{"fact"},
				},
			},
		},
		{
			"type": "function",
			"function": map[string]any{
				"name":        "forget_fact",
				"description": "Забыть/удалить сохранённый факт из долговременной памяти по ключевому слову.",
				"parameters": map[string]any{
					"type": "object",
					"properties": map[string]any{
						"keyword": map[string]any{"type": "string", "description": "Ключевое слово факта"},
					},
					"required": []string{"keyword"},
				},
			},
		},
		{
			"type": "function",
			"function": map[string]any{
				"name":        "set_voice",
				"description": "Сменить голос озвучки Кати. Доступны: shitova.gpu (основной женский), jane, omazh, oksana, zahar (мужской), ermil (мужской), kostya (мужской).",
				"parameters": map[string]any{
					"type": "object",
					"properties": map[string]any{
						"voice": map[string]any{"type": "string", "enum": []string{"shitova.gpu", "jane", "omazh", "oksana", "zahar", "ermil", "kostya"}},
					},
					"required": []string{"voice"},
				},
			},
		},
	}...)
	if mcp != nil {
		base = append(base, mcp.ToolDefs()...)
	}
	return base
}

func getCurrentVolume() int {
	out, err := exec.Command("amixer", "get", "Master").Output()
	if err != nil {
		return 50
	}
	re := regexp.MustCompile(`\[(\d+)%\]`)
	if m := re.FindStringSubmatch(string(out)); m != nil {
		if v, err := strconv.Atoi(m[1]); err == nil {
			return v
		}
	}
	return 50
}

func setSystemVolume(pct int) int {
	if pct < 0 {
		pct = 0
	}
	if pct > 100 {
		pct = 100
	}
	_ = exec.Command("amixer", "-q", "set", "Master", fmt.Sprintf("%d%%", pct)).Run()
	return pct
}

// Instant <10ms local commands (native volume + media via Quasar TCP IPC) without waiting for LLM.
func tryLocalCommand(q string, quasar *QuasarIPC) bool {
	low := strings.Trim(strings.ToLower(strings.TrimSpace(q)), ".!?, ")

	switch low {
	case "громче", "прибавь звук", "сделай громче", "сделай погромче", "погромче":
		quasar.SetVolume(quasar.GetVolume() + 15)
		return true
	case "тише", "убавь звук", "сделай тише", "сделай потише", "потише":
		quasar.SetVolume(quasar.GetVolume() - 15)
		return true
	case "пауза", "стоп", "хватит", "останови музыку", "выключи музыку":
		quasar.ControlMedia("pause")
		return true
	case "продолжи", "играй", "включи музыку обратно":
		quasar.ControlMedia("play")
		return true
	case "дальше", "следующий", "следующий трек":
		quasar.ControlMedia("next")
		return true
	case "назад", "предыдущий", "предыдущий трек":
		quasar.ControlMedia("prev")
		return true
	}

	volRe := regexp.MustCompile(`^(?:сделай |поставь )?(?:громкость|звук)(?: на)? (\d+)(?:\s*(?:процент\w*|%))?$`)
	if m := volRe.FindStringSubmatch(low); m != nil {
		n, _ := strconv.Atoi(m[1])
		if n <= 10 {
			n *= 10
		}
		quasar.SetVolume(n)
		return true
	}
	return false
}

func decodeHTMLEntities(s string) string {
	return strings.NewReplacer(
		"&quot;", "\"", "&amp;", "&", "&#x27;", "'", "&#39;", "'",
		"&lt;", "<", "&gt;", ">", "&nbsp;", " ", "&mdash;", "—", "&laquo;", "«", "&raquo;", "»",
	).Replace(s)
}

func executeTool(client *http.Client, mcp *MCPManager, quasar *QuasarIPC, mem *MemoryStore, onSetVoice func(string), name, argsJSON string, onTimerRing func(string)) string {
	log.Printf("[TOOL] %s(%s)", name, argsJSON)
	if res, ok := mcp.TryCall(name, argsJSON); ok {
		return res
	}
	var args map[string]any
	_ = json.Unmarshal([]byte(argsJSON), &args)

	switch name {
	case "get_current_time":
		loc := time.FixedZone("MSK", 3*3600)
		now := time.Now().In(loc)
		days := []string{"воскресенье", "понедельник", "вторник", "среда", "четверг", "пятница", "суббота"}
		return fmt.Sprintf("Сейчас %02d:%02d, %s, %02d.%02d.%04d (МСК).",
			now.Hour(), now.Minute(), days[now.Weekday()], now.Day(), now.Month(), now.Year())

	case "set_volume":
		cur := quasar.GetVolume()
		if p, ok := args["percent"].(float64); ok && p >= 0 {
			pct := int(p)
			if pct > 0 && pct <= 10 {
				pct *= 10
			}
			return fmt.Sprintf("Громкость установлена на %d%%.", quasar.SetVolume(pct))
		}
		if d, ok := args["delta"].(float64); ok && d != 0 {
			return fmt.Sprintf("Громкость изменена на %d%%.", quasar.SetVolume(cur+int(d)))
		}
		return fmt.Sprintf("Текущая громкость %d%%.", cur)

	case "control_media":
		act, _ := args["action"].(string)
		quasar.ControlMedia(act)
		return "Команда плееру выполнена: " + act

	case "delegate_to_station":
		cmdText, _ := args["command"].(string)
		if cmdText != "" {
			// Silence Alice's duplicate voice confirmation ("Включаю Мою волну") so ONLY Katya speaks while music starts!
			quasar.SuppressAliceTTS(7 * time.Second)
			quasar.SendTextToAlice(cmdText)
			return "Команда передана встроенной системе колонки."
		}
		return "Не удалось передать команду."

	case "remember_fact":
		fact, _ := args["fact"].(string)
		if mem != nil {
			return mem.Add(fact)
		}
		return "Память недоступна."

	case "forget_fact":
		kw, _ := args["keyword"].(string)
		if mem != nil {
			return mem.Forget(kw)
		}
		return "Память недоступна."

	case "set_voice":
		v, _ := args["voice"].(string)
		if v != "" && onSetVoice != nil {
			onSetVoice(v)
			return "Голос переключён на " + v
		}
		return "Не удалось сменить голос."

	case "set_timer":
		sec := 0
		if s, ok := args["seconds"].(float64); ok {
			sec = int(s)
		}
		label, _ := args["label"].(string)
		if sec <= 0 || sec > 86400 {
			return "Некорректное время таймера."
		}
		go func() {
			time.Sleep(time.Duration(sec) * time.Second)
			if onTimerRing != nil {
				msg := "Таймер сработал!"
				if label != "" {
					msg = fmt.Sprintf("Таймер %s сработал!", label)
				}
				onTimerRing(msg)
			}
		}()
		return fmt.Sprintf("Таймер на %d секунд установлен.", sec)

	case "get_weather":
		city, _ := args["city"].(string)
		if city == "" {
			city = "Kazan"
		}
		geoURL := "https://geocoding-api.open-meteo.com/v1/search?count=1&language=ru&name=" + url.QueryEscape(city)
		req, _ := http.NewRequest("GET", geoURL, nil)
		req.Header.Set("User-Agent", "KatyaStation/5.0")
		if resp, err := client.Do(req); err == nil {
			raw, _ := io.ReadAll(resp.Body)
			resp.Body.Close()
			var geo struct {
				Results []struct {
					Name string  `json:"name"`
					Lat  float64 `json:"latitude"`
					Lon  float64 `json:"longitude"`
				} `json:"results"`
			}
			if json.Unmarshal(raw, &geo) == nil && len(geo.Results) > 0 {
				g := geo.Results[0]
				wURL := fmt.Sprintf("https://api.open-meteo.com/v1/forecast?latitude=%.4f&longitude=%.4f&current=temperature_2m,apparent_temperature,relative_humidity_2m,wind_speed_10m,weather_code&daily=temperature_2m_max,temperature_2m_min,precipitation_probability_max&forecast_days=2&timezone=auto", g.Lat, g.Lon)
				if wr, werr := client.Get(wURL); werr == nil {
					wb, _ := io.ReadAll(wr.Body)
					wr.Body.Close()
					var w struct {
						Current struct {
							Temp     float64 `json:"temperature_2m"`
							Feels    float64 `json:"apparent_temperature"`
							Humidity int     `json:"relative_humidity_2m"`
							Wind     float64 `json:"wind_speed_10m"`
							Code     int     `json:"weather_code"`
						} `json:"current"`
						Daily struct {
							Max  []float64 `json:"temperature_2m_max"`
							Min  []float64 `json:"temperature_2m_min"`
							Prob []int     `json:"precipitation_probability_max"`
						} `json:"daily"`
					}
					if json.Unmarshal(wb, &w) == nil {
						res := fmt.Sprintf("Погода в городе %s сейчас: %.1f°C (ощущается %.1f°C), влажность %d%%, ветер %.1f км/ч, WMO-код %d.",
							g.Name, w.Current.Temp, w.Current.Feels, w.Current.Humidity, w.Current.Wind, w.Current.Code)
						if len(w.Daily.Max) >= 2 {
							res += fmt.Sprintf(" Завтра: от %.0f до %.0f°C, вероятность осадков %d%%.", w.Daily.Min[1], w.Daily.Max[1], w.Daily.Prob[1])
						}
						return res
					}
				}
			}
		}
		return "Не удалось получить погоду."

	case "get_currency_rates":
		resp, err := client.Get("https://www.cbr-xml-daily.ru/daily_json.js")
		if err != nil {
			return "Не удалось получить курсы ЦБ."
		}
		defer resp.Body.Close()
		var d struct {
			Valute map[string]struct {
				Nominal int     `json:"Nominal"`
				Value   float64 `json:"Value"`
			} `json:"Valute"`
		}
		_ = json.NewDecoder(resp.Body).Decode(&d)
		var out []string
		for _, code := range []string{"USD", "EUR", "CNY", "GBP", "TRY"} {
			if v, ok := d.Valute[code]; ok {
				out = append(out, fmt.Sprintf("%d %s = %.2f руб", v.Nominal, code, v.Value))
			}
		}
		return "Официальные курсы ЦБ РФ: " + strings.Join(out, "; ")

	case "web_search":
		q, _ := args["query"].(string)
		if q == "" {
			return "Пустой запрос."
		}
		var results []string
		form := url.Values{"q": {q}, "kl": {"ru-ru"}}
		req, _ := http.NewRequest("POST", "https://html.duckduckgo.com/html/", bytes.NewBufferString(form.Encode()))
		req.Header.Set("Content-Type", "application/x-www-form-urlencoded")
		req.Header.Set("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36")
		if resp, err := client.Do(req); err == nil {
			raw, _ := io.ReadAll(io.LimitReader(resp.Body, 220000))
			resp.Body.Close()
			linkRe := regexp.MustCompile(`class="result__a"[^>]*href="([^"]+)"[^>]*>(.*?)</a>`)
			snipRe := regexp.MustCompile(`class="result__snippet"[^>]*>(.*?)</a>`)
			links := linkRe.FindAllStringSubmatch(string(raw), 5)
			snips := snipRe.FindAllStringSubmatch(string(raw), 5)
			for i := 0; i < len(links); i++ {
				href := links[i][1]
				if u, err := url.Parse(href); err == nil {
					if uddg := u.Query().Get("uddg"); uddg != "" {
						href = uddg
					}
				}
				title := spaceRe.ReplaceAllString(decodeHTMLEntities(htmlTagRe.ReplaceAllString(links[i][2], " ")), " ")
				snip := ""
				if i < len(snips) {
					snip = spaceRe.ReplaceAllString(decodeHTMLEntities(htmlTagRe.ReplaceAllString(snips[i][1], " ")), " ")
				}
				results = append(results, fmt.Sprintf("%d. %s\n   URL: %s\n   %s", i+1, strings.TrimSpace(title), href, strings.TrimSpace(snip)))
			}
		}
		wURL := "https://ru.wikipedia.org/w/api.php?action=query&list=search&srlimit=2&format=json&utf8=1&srsearch=" + url.QueryEscape(q)
		req2, _ := http.NewRequest("GET", wURL, nil)
		req2.Header.Set("User-Agent", "KatyaStation/5.0")
		if r2, e2 := client.Do(req2); e2 == nil {
			var wr struct {
				Query struct {
					Search []struct {
						Title   string `json:"title"`
						Snippet string `json:"snippet"`
					} `json:"search"`
				} `json:"query"`
			}
			_ = json.NewDecoder(r2.Body).Decode(&wr)
			r2.Body.Close()
			for _, s := range wr.Query.Search {
				clean := spaceRe.ReplaceAllString(decodeHTMLEntities(htmlTagRe.ReplaceAllString(s.Snippet, " ")), " ")
				wLink := "https://ru.wikipedia.org/wiki/" + url.PathEscape(strings.ReplaceAll(s.Title, " ", "_"))
				results = append(results, fmt.Sprintf("Википедия — %s (%s): %s", s.Title, wLink, strings.TrimSpace(clean)))
			}
		}
		if len(results) == 0 {
			return "По запросу ничего не нашлось."
		}
		return strings.Join(results, "\n")

	case "fetch_webpage":
		rawURL, _ := args["url"].(string)
		if !strings.HasPrefix(rawURL, "http://") && !strings.HasPrefix(rawURL, "https://") {
			return "Некорректный URL."
		}
		req, _ := http.NewRequest("GET", rawURL, nil)
		req.Header.Set("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36")
		req.Header.Set("Accept-Language", "ru-RU,ru;q=0.9,en;q=0.8")
		resp, err := client.Do(req)
		if err != nil {
			return fmt.Sprintf("Не удалось открыть страницу: %v", err)
		}
		defer resp.Body.Close()
		raw, _ := io.ReadAll(io.LimitReader(resp.Body, 250000))
		cleaned := scriptStyleRe.ReplaceAllString(string(raw), " ")
		cleaned = htmlTagRe.ReplaceAllString(cleaned, " ")
		cleaned = spaceRe.ReplaceAllString(decodeHTMLEntities(cleaned), " ")
		cleaned = strings.TrimSpace(cleaned)
		runes := []rune(cleaned)
		if len(runes) > 3500 {
			cleaned = string(runes[:3500])
		}
		if cleaned == "" {
			return "Страница пуста или требует JavaScript."
		}
		return cleaned
	}
	return "Неизвестная функция."
}
