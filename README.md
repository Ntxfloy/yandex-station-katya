# Katya — Автономный ИИ-ассистент + Low-Latency PC Audio для рутованной Яндекс Станции Лайт 1 (`yandexmicro`)

Полностью автономный голосовой ИИ-ассистент **«Катя»** на Go (`ARM64`, `CGO_ENABLED=0`), работающий прямо на рутованной **Яндекс Станции Лайт 1 (`YNDX-00025` / `yandexmicro`, ядро `aarch64`, 238 МБ RAM)** параллельно с родной **Алисой** — без постоянно включённого ПК.

---

## Главные возможности

- **Аппаратный эходав и шумодав (`yio_audio:9850`, канал `vqe_0`):** забирает очищенный от музыки и эха 16 кГц моно поток напрямую из `maind` по локальному TCP — без правки `/etc/asound.conf`, с мягким `tanh`-лимитером.
- **Полное сосуществование с родной Алисой (`aliced:9875`):**
  - Отслеживает живое состояние Алисы (`IDLE / LISTENING / SPEAKING / BUSY`) и мгновенно уступает LED-кольцо с сохранением/восстановлением ядерных триггеров `led_ring_fb`.
  - При делегировании команд вроде *«включи Мою волну»* или *«включи свет»* глушит дублирующую озвучку Алисы через `STOP_TTS (14)`, оставляя музыку/действие работать.
  - Учитывает кнопку аппаратного мьюта (`/data/quasar/data/is_speaker_muted`).
- **Нативная громкость (`iohub_clients:9910` / `stereo_pair:9921`):** синхронизирует громкость одновременно с LED-кольцом и приложением Яндекс Дома.
- **Умный голосовой UX:**
  - Активация голосом на **«Катя»** (Sherpa-ONNX Russian Zipformer INT8 KWS, `--num-threads=1`, `OMP_WAIT_POLICY=PASSIVE`).
  - **5-секундный режим непрерывного диалога** после ответа без повторного «Катя».
  - **Мгновенный «Стоп» / «Хватит»** (двойная страховка: KWS + родной `CommandSpotterCapability`) и безопасное перебивание через `SIGINT` (никогда `SIGKILL` на ALSA `dmix`!).
  - **Авто-шёпот:** акустический детектор (`ZCR` + автокорреляция) автоматически отвечает шёпотом (`<speaker is_whisper="true">`), если шепнуть.
  - **100% анонимный Yandex Uniproxy ASR + Studio TTS (`48 kHz`):** свежий случайный UUID на каждое соединение, без `oauth_token`.
- **Любая OpenAI-совместимая LLM + Streamable HTTP MCP:**
  - Поддержка tool calling (до 4 раундов), долговременная память (`memory.json`), смена голоса голосом, погода, курсы ЦБ, таймеры.
  - Готовый стек **`SearXNG + isokoliuk/mcp-searxng`** в `5_VPS_MCP_Search/` для быстрого поиска через Google/Яндекс/Bing без капч и лимитов.
- **Веб-панель управления на колонке (`http://<IP_СТАНЦИИ>:8088`):**
  - Живой выпадающий список моделей (`/api/models`), статус `VQE AEC`, микрофона, Алисы, MCP, RAM/Swap, ползунок нативной громкости, редактор промпта/памяти/MCP и живые логи.
- **Ультра-низкая задержка звука с Windows ПК (`~25 мс`, UDP `:17788`):**
  - `1_PC_Audio_Cast/` — чистый Go WASAPI Loopback передатчик (48 кГц стерео `S16_LE`, пакеты по 5 мс без фрагментации, без сторонних DLL).
  - На Станции приёмник `pc_audio.go` плавно приглушает звук с ноутбука на `-16 дБ`, когда говорит Катя или Алиса.

---

## Структура репозитория

```text
├── 1_PC_Audio_Cast/           # Windows WASAPI Loopback -> UDP :17788 (~25ms)
├── 2_Katya_Assistant/         # Исходники Кати (Go ARM64), config.example.json, katya_keywords.txt
│   └── src/
├── 3_Station_Backups/         # Примеры/патчи системных конфигов (S99katya + zram0, launch.json без телеметрии/OTA, unbound.conf.head)
├── 4_Root_Stand_Archive/      # WinDivert helper (hotspot_divert.py); сам стенд рутирования см. krevetkqqq/lite-kit
├── 5_VPS_MCP_Search/          # Docker Compose для SearXNG + mcp-searxng (Streamable HTTP + Bearer auth)
└── 6_Android_App/             # Android-приложения с ядром на Rust: Katya Cast & Control + системный эквалайзер Katya EQ (phone_eq/)
```

---

## Быстрая сборка

### 1. Сборка Кати под Яндекс Станцию Лайт 1 (`aarch64` ядро)
```bash
cd 2_Katya_Assistant/src
GOOS=linux GOARCH=arm64 CGO_ENABLED=0 go build -ldflags="-s -w" -o ../katya_arm64 .
```
Скопируйте `2_Katya_Assistant/config.example.json` в `config.json`, впишите свой API-ключ и (опционально) адрес MCP-сервера, залейте в `/bkupgrade/katya/` на Станции и добавьте `/etc/init.d/S99katya` (из `3_Station_Backups/patched/S99katya`, он же включает 64 МБ `/dev/zram0`).

### 2. Сборка Windows-передатчика звука (`katya_cast.exe`)
```bash
cd 1_PC_Audio_Cast
GOOS=windows GOARCH=amd64 CGO_ENABLED=0 go build -ldflags="-s -w" -o katya_cast.exe .
```
Запуск: `katya_cast.exe -ip <IP_СТАНЦИИ>` (или через `Запустить_звук_на_Станцию.bat`).

### 3. Поднятие MCP-поиска (`SearXNG + mcp-searxng`) на VPS
```bash
cd 5_VPS_MCP_Search
# Замените CHANGE_ME_* в searxng/settings.yml и docker-compose.yml
docker compose up -d
```
После запуска добавьте `http://<YOUR_VPS_IP>:3847/mcp` с заголовком `Authorization: Bearer <TOKEN>` в веб-панели Кати (`:8088`).

---

## Благодарности сообществу

При разработке использованы наработки и реверс-инжиниринг протоколов Quasar IPC из проектов сообщества: `tangenx/station-wakeword`, `Yandex-Station-Universal-Repo/station-volume`, `Horohi/soloist-station-lite`, `klockky/spotiya`, `skrashevich/quasar-bridge`, `Marker284/yandex-station-extended`, `rison1337/Alisa-ChatGPT-voice-assistant` и `krevetkqqq/lite-kit`.
