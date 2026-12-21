# Tez Connect для macOS

Версия для Mac пока **только подключается** к другим компьютерам (Windows): видит их экран и управляет ими.
Подключиться к самому Mac пока нельзя — захват экрана, кодирование и ввод на macOS ещё не написаны
(ScreenCaptureKit, VideoToolbox, CGEvent — следующий этап).

## Что отличается от Windows

| Часть | Windows | macOS |
|---|---|---|
| Шифрование WebRTC (str0m) | `wincrypto` | `apple-crypto` |
| Хранение входа на сервер | файл, зашифрованный DPAPI | Связка ключей, служба `uz.tezconnect.nexdesk.server-login` |
| Одна копия программы | именованное событие Windows | блокировка файла в `$TMPDIR` |
| Хэши (TURN, код проверки) | RustCrypto — одинаково везде | RustCrypto |
| Входящие подключения | есть | выключены: на сервере `allow_incoming=false`, в LAN запрос отклоняется сразу |
| Интерфейс | всё | без раздела «Безопасность», настроек видео, порта и «Проверить показ экрана» |
| Клавиши при управлении | как есть | Cmd работает как Ctrl (Cmd+C → Ctrl+C), выключается в настройках |
| Зритель | WebView2 (Chromium) | WKWebView (Safari) |

Флаг в коде: `app::CAN_HOST` (`true` только на Windows), в интерфейсе — `DeviceOverview.canHost`.

## Сборка на GitHub (без своего Mac)

`.github/workflows/build-macos.yml` собирает программу на Mac-машине GitHub при каждом push в `main` и в каждом
pull request (кроме изменений только в документации) и вручную («Actions → Build macOS → Run workflow», с галочкой
для универсальной сборки Apple Silicon + Intel). Шаги: тесты фронтенда, `cargo test --lib`, `npx tauri build`,
проверка подписи (`codesign --verify --deep --strict`). Готовый `.dmg` — в разделе «Artifacts» запуска, хранится
14 дней.

Push и pull request собирают только для Apple Silicon (так быстрее). Тег выпуска (`v0.2.2` …) собирает один
универсальный `.dmg` для Apple Silicon и Intel (сборка идёт примерно вдвое дольше): задание `release` ждёт до 30
минут, пока сборка Windows создаст выпуск на GitHub, и прикладывает к нему `.dmg` (пробелы в имени меняются на
точки: `Tez.Connect_0.2.2_universal.dmg`; выпуски до 0.2.2 — только `…_aarch64.dmg` для Apple Silicon). Публиковать черновик выпуска лучше после того, как оба файла на месте. Если
Mac-машина GitHub так и не нашлась («The job was not acquired by Runner…»), достаточно перезапустить запуск: «Re-run
failed jobs».

## Сборка на Mac

Собрать для macOS можно только на Mac (Apple Silicon или Intel, macOS 11+).

```sh
# один раз
xcode-select --install
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
brew install node          # или установщик Node.js 20+ с nodejs.org

# в папке проекта
npm install
npx tauri build            # → src-tauri/target/release/bundle/macos/Tez Connect.app и bundle/dmg/*.dmg
```

Для Apple Silicon и Intel одним файлом: `rustup target add x86_64-apple-darwin aarch64-apple-darwin` и
`npx tauri build --target universal-apple-darwin`.

## Запуск без подписи

Сертификата Apple Developer нет, поэтому сборка подписана «ad hoc» (`"signingIdentity": "-"` в
`tauri.macos.conf.json`): подпись цельная, но без разработчика. Файл, скачанный из интернета или мессенджера, macOS
помечает карантином, и при первом запуске пишет «Apple не может проверить, что в приложении нет вредоносного ПО».
Открыть: «Системные настройки → Конфиденциальность и безопасность» → внизу «Tez Connect заблокирован…» → «Всё равно
открыть» (на macOS 14 и старше хватает правого клика по приложению → «Открыть»).

Сборки до 0.2.1 подписаны не целиком (подпись есть только у исполняемого файла), и macOS называет их
«повреждёнными». Для них: перетащить `Tez Connect.app` в «Программы» и выполнить в Терминале
`xattr -dr com.apple.quarantine "/Applications/Tez Connect.app"` — команда снимает карантин только с этого
приложения.

Для раздачи без предупреждений нужны подпись Developer ID и нотаризация (аккаунт Apple Developer, 99 $ в год):
`signingIdentity` с именем сертификата и переменные окружения `APPLE_*` при сборке.

## Что проверить на Mac

1. Запуск, регистрация на сервере, ID на главной странице; текст «С этого компьютера можно подключаться к другим…».
2. Вход сохраняется после перезапуска (Связка ключей → «uz.tezconnect.nexdesk.server-login»).
3. Второй запуск из терминала не создаёт вторую копию.
4. Подключение к Windows-ПК через интернет, видео в WKWebView, код проверки, обмен версиями.
5. Мышь, колесо, клавиатура; Cmd+C / Cmd+V на Windows копируют и вставляют.
6. Запрос с другого компьютера к этому Mac отклоняется сразу («подключения выключены»).
