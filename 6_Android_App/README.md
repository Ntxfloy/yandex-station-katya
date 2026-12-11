# Katya Cast & Control — Android-приложение с ядром на Rust

Пульт и передатчик звука для рутованной Яндекс Станции Лайт с ассистентом «Катя». Работает со Станцией **из коробки**: протокол `KAST` (UDP :17788) и REST API `web_ui.go` (:8088) без изменений.

## Архитектура

```text
6_Android_App/
├── rust_core/            # 100% логики: libkatya_core.so (cdylib) + rlib для cargo test
│   └── src/
│       ├── protocol.rs   # KAST: 968 байт = "KAST" + u32 LE seq + 240 стерео-фреймов S16_LE; тестовый аккорд 0.6 с
│       ├── dsp.rs        # transparent_limit (y=x при |x|<=0.96), гейн 0.25..4, RMS-автоуровень 200 мс/~2.5 с,
│       │                 # линейный ресемплер с сохранением фазы, детектор тишины > 1 с
│       ├── pipeline.rs   # zero-alloc: байты AudioRecord (f32/i16, 1..8 кан., 8..192 кГц) -> пакеты KAST
│       ├── streamer.rs   # socket2 UDP, IP_TOS=0xB8 (WMM Voice), SO_SNDBUF 32K, неблокирующий, raw fd, горячая смена IP (AtomicU64)
│       ├── http.rs       # HTTP/1.1 на TcpStream (Content-Length + chunked, общий дедлайн), без TLS
│       ├── api.rs        # типизированный клиент всех 10 эндпоинтов :8088
│       ├── discovery.rs  # кэш IP -> подсети от Android (/24,/16,/8, без хардкода) -> турбо-скан 56 потоков
│       ├── engine.rs     # KatyaEngine: self-healing монитор (3 ошибки / смена Wi-Fi -> перескан), метрики, тест-тон
│       └── jni_bridge.rs # JNI без unwrap: JSON-конверт {ok,data|error}, Box<Arc<Engine>> handle, DirectByteBuffer zero-copy
├── android/              # тонкий слой Kotlin + Jetpack Compose (minSdk 26, target/compile 35)
│   └── app/src/main/java/com/katya/cast/
│       ├── core/         # KatyaCore (external fun), Katya (фасад, suspend), Models
│       ├── net/          # WifiNetworkHelper: IPv4+prefix в Rust, bindProcessToNetwork, bindSocket(fd), VPN-предупреждение
│       ├── service/      # AudioCastService (FGS), AudioRecordFactory, CaptureThread (URGENT_AUDIO)
│       └── ui/           # 3 вкладки Material 3 в палитре веб-панели Кати
├── build_android.ps1     # сборка в одну команду
└── STATION_NOTES.md      # необязательные идеи для стороны Станции
```

Горячий путь: `AudioRecord.read(directBuf)` -> `nativePushAudio(handle, buf, len, isFloat, rate, ch)` -> Rust читает память буфера напрямую (`get_direct_buffer_address`), DSP и упаковка на стеке, `send_to` неблокирующего сокета. Ни одной heap-аллокации на буфер. Метрики (`packets_sent`, `in/out_peak`, `gain`, `is_silent`, `dropped`) — атомики, UI читает их в преаллоцированный `LongArray` без блокировок.

## Сборка в одну команду

```powershell
cd C:\Users\Ayder\Desktop\YandexStation_Katya\6_Android_App
powershell -ExecutionPolicy Bypass -File .\build_android.ps1            # тесты + .so + debug APK
.\build_android.ps1 -Release                                            # release (R8), подпись debug-ключом
.\build_android.ps1 -SkipTests -Install                                 # + adb install -r
.\build_android.ps1 -RustOnly                                           # только cargo test + .so
```

Скрипт сам: находит SDK/NDK/JBR, ставит `aarch64-linux-android` + `armv7-linux-androideabi`, ставит `cargo-ndk`, гоняет `cargo test`, собирает `.so` (с проверкой 16 KB выравнивания), пишет `local.properties`, при отсутствии создаёт Gradle wrapper 8.11.1 и собирает APK в `dist/KatyaCast-debug.apk`.

Требования: Rust (rustup), Android Studio (SDK + NDK side-by-side + встроенный JBR 17/21), интернет при первой сборке (Gradle/AGP 8.7.3/Kotlin 2.1.0/Compose BOM 2024.12.01; платформа android-35 докачается автоматически).

Только тесты ядра: `cd rust_core && cargo test` (51 тест: протокол, DSP, ресемплер, тишина, автоуровень, подсети /24 /16 /8, мок-Станция, параллельный скан, self-healing, JSON всех эндпоинтов).

## Использование

1. Телефон в той же Wi-Fi сети, что и Станция. Открыть приложение: ядро проверит последний IP, иначе «Найти Станцию» (1–2 с на /24). Можно ввести IP/порты вручную.
2. «Передать звук на Станцию»: **Системный звук** (Android 10+, диалог MediaProjection, на Android 14+ запрашивается весь экран) или **Рация** (микрофон, Android 8+).
3. Шторка: IP Станции, LIVE/Тишина, кнопки Стоп / Тише −10% / Громче +10%.
4. Вкладки: «Пульт и Звук» (VU-метр, тест звука, гейн 0.5–3.0×, RMS-автоуровень, громкость с дебаунсом 120 мс, Стоп речь, Новый диалог, телеметрия), «Диалог и Голос» (`/api/ask`, `/api/say` + шёпот), «Настройки» (модель, голос, auto_whisper, промпт, MCP, память, живые логи с копированием).

## Важные детали

* Android 14/15: `startForeground(..., MEDIA_PROJECTION)` вызывается строго **до** `getMediaProjection()`, `MediaProjection.Callback` регистрируется до `AudioRecord`.
* Wi-Fi + мобильный интернет: процесс привязывается к Wi-Fi (`bindProcessToNetwork`), UDP-сокет Rust — явно (`Network.bindSocket` через дубликат `ParcelFileDescriptor`). При активном VPN привязки не делаются (показывается предупреждение).
* Смена IP Станции (DHCP): 3 неудачных опроса `/api/status` или событие Wi-Fi -> перескан -> новая цель атомарно подхватывается и API, и UDP-стримом без перезапуска захвата.
* Тишина > 1.0 с -> отправка на паузе (Станция через 1.5 с чисто закрывает `aplay`), звук -> мгновенное возобновление с 5-мс fade-in.
* Лимитер: асимптота 0.9999 вместо 1.0 (в f64 `tanh` насыщается до ровно 1.0) — гарантирует `|y| < 1` и отсутствие клиппинга int16; при `|x| <= 0.96` — бит-в-бит `y = x`.
* Release-профиль `panic = "abort"`: код ядра не содержит паникующих путей (`unwrap` нет), все ошибки возвращаются в Kotlin как JSON; `catch_unwind` страхует debug-сборки.
* Секреты Станции (`opencode_key`) не моделируются и нигде не сохраняются.


## Эквалайзер (вкладка «Эквалайзер»)

Весь DSP — в Rust (`rust_core/src/eq.rs`), стоит в тракте сразу после ресемплера:
`AudioRecord -> ресемплер 48 кГц -> EQ -> гейн / RMS-автоуровень -> прозрачный лимитер -> KAST UDP`.

| Блок | Что делает |
|---|---|
| 10 полос 31 Гц … 16 кГц | peaking RBJ, Q 1.41 (октава), ±12 дБ, шаг 0.5 дБ |
| Бас-буст | low-shelf 0..+12 дБ, частота 40..250 Гц |
| Верха | high-shelf 7.5 кГц, ±12 дБ |
| Виртуальный бас | гармоники 2f/4f из баса < 120 Гц (психоакустика для маленького динамика) |
| Защита динамика | ФВЧ Баттерворта 2-го порядка 30..150 Гц |
| Авто-запас | предусилитель опускается на пик подъёма АЧХ -> буст не уходит в лимитер |
| Предусиление | ручное -12..+6 дБ |

* Изменения на лету без щелчков (параметры доезжают блоками по 32 сэмпла, смена пресета за ~40–60 мс).
* Плоский или выключенный EQ = бит-в-бит обход (проверено тестом).
* Аудио-поток не блокируется: настройки читаются через счётчик поколений + `try_lock`, аллокаций нет.
* 12 встроенных пресетов (Ровно, Станция Лайт+, Бас-буст, Мега-бас, Хип-хоп, Электро, Рок, Поп, Джаз, Классика, Голос, Ночной)
  + свои пресеты (хранятся на телефоне). Текущие настройки сохраняются и применяются при старте ядра.
* Тестовый аккорд идёт мимо EQ (это проверка связи, а не музыка).

JNI: `KatyaCore.nativeEq(handle, method, json)`, `method` = `get` | `set` | `preview` | `presets`.
