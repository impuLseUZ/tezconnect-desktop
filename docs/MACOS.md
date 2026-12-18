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
для универсальной сборки Apple Silicon + Intel). Шаги: тесты фронтенда, `cargo test --lib`, `npx tauri build`.
Готовый `.dmg` (без подписи) — в разделе «Artifacts» запуска, хранится 14 дней.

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

Пока программа не подписана сертификатом Apple Developer, macOS при первом запуске скажет «не удаётся проверить
разработчика». Открыть: правый клик по `Tez Connect.app` → «Открыть» → «Открыть». Для раздачи пользователям нужны
подпись и нотаризация (аккаунт Apple Developer, 99 $ в год) — настраиваются в `tauri.macos.conf.json`
(`signingIdentity`) и переменными окружения при сборке.

## Что проверить на Mac

1. Запуск, регистрация на сервере, ID на главной странице; текст «С этого компьютера можно подключаться к другим…».
2. Вход сохраняется после перезапуска (Связка ключей → «uz.tezconnect.nexdesk.server-login»).
3. Второй запуск из терминала не создаёт вторую копию.
4. Подключение к Windows-ПК через интернет, видео в WKWebView, код проверки, обмен версиями.
5. Мышь, колесо, клавиатура; Cmd+C / Cmd+V на Windows копируют и вставляют.
6. Запрос с другого компьютера к этому Mac отклоняется сразу («подключения выключены»).
