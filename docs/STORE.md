# Microsoft Store

Через Store Tez Connect ставится без предупреждений SmartScreen: Store сам подписывает пакет MSIX. Обновления
пользователи получают от Store автоматически.

## Сборка пакета

```powershell
# пакет для отправки в Store: src-tauri\target\msix\TezConnect_<версия>_x64.msix
powershell -ExecutionPolicy Bypass -File src-tauri\msix\build-msix.ps1 -Build

# проверка на этом ПК (нужен режим разработчика Windows): установить из папки, потом удалить
powershell -ExecutionPolicy Bypass -File src-tauri\msix\build-msix.ps1 -Register
powershell -ExecutionPolicy Bypass -File src-tauri\msix\build-msix.ps1 -Unregister
```

- `src-tauri/msix/AppxManifest.xml` — шаблон манифеста; `src-tauri/msix/identity.json` — данные из Partner Center
  (пока в нём временные значения для проверки на этом ПК).
- Версия пакета — из `Cargo.toml` с четвёртой частью `0` (Store требует): `0.2.0` → `0.2.0.0`. Каждая отправка в
  Store — новая версия.
- Пакет не подписывается: Store подписывает сам.

## Что в пакете иначе, чем в версии с сайта

| Что | Как |
|---|---|
| Автозапуск | Через `StartupTask` пакета (`TezConnectStartup`), а не запись в реестре. Переключатель «Запускать вместе с Windows» работает как раньше. Если человек выключил автозапуск в Диспетчере задач, включить его можно только там — программа так и скажет |
| Запуск в трее при входе | Программа узнаёт запуск через `StartupTask` (`ActivationKind::StartupTask`) |
| Обновления | Проверка `latest.json` с сайта выключена: обновляет Store |
| Папка данных и реестр | Без виртуализации (`desktop6:*WriteVirtualization = disabled`): общие с версией с сайта. Тот же ID и вход после перехода на версию из Store |
| Брандмауэр | Правила в манифесте: UDP — видео, TCP 47800–47899 — запросы по LAN. Windows не спрашивает о сети |
| Захват экрана и ввод | `runFullTrust` — обычное настольное приложение |

В коде: `app::package::is_packaged()`, `app::package::startup`, `app::package::launched_at_startup()`.

## Partner Center

1. Регистрация: `storedeveloper.microsoft.com` (бесплатно), учётная запись Microsoft, проверка личности.
2. «Apps and games» → «New product» → «MSIX or PWA app» → зарезервировать имя **Tez Connect**.
3. «Product management» → «Product identity»: скопировать в `identity.json`
   - `Package/Identity/Name` → `identityName`,
   - `Package/Identity/Publisher` → `publisher`,
   - `Package/Properties/PublisherDisplayName` → `publisherDisplayName`.
4. Собрать пакет (`-Build`), загрузить `.msix` в «Packages».
5. Заполнить страницу (тексты ниже), возрастной рейтинг (анкета IARC: без насилия, есть передача данных между
   пользователями — удалённый доступ), цену (бесплатно), страны.
6. Ссылка на политику конфиденциальности — обязательна (страница на сайте).
7. Отправить на проверку («Submit to the Store»). Обычно несколько дней.

### Ограниченные возможности (restricted capabilities)

При отправке Store спросит, зачем они. Ответ (английский):

- **runFullTrust** — *Tez Connect is a remote desktop app. The host side captures the screen with Windows Graphics
  Capture, encodes video with Media Foundation and applies the remote mouse and keyboard with SendInput, which require
  a full-trust desktop process. Every incoming connection must be approved by the person at the computer.*
- **unvirtualizedResources** — *The app keeps its device identity and settings in %APPDATA%\uz.tezconnect.nexdesk so
  that users moving from the version on our website (tezconnect.uz) to the Store version keep the same Remote ID and
  sign-in, and the two copies never run at the same time.*

### Примечание для проверяющих (Notes for certification)

*Tez Connect is a remote desktop app (like AnyDesk or TeamViewer). To test: install it on two Windows PCs, read
the 9-digit ID on one, enter it on the other and press Connect. The first PC shows a request window; nobody can see
or control it without pressing Allow, and control of mouse and keyboard is a separate choice in that window. The
session can be ended from either side at any time. The app connects to our signaling server go.tezconnect.uz; video
goes directly between the PCs or through our TURN relay.*

## Тексты для страницы в Store

### Русский

**Название:** Tez Connect

**Кратко (до 100 символов):** Удалённый доступ к компьютеру по ID: экран и управление, с согласием на каждое подключение.

**Описание:**
Tez Connect — удалённый рабочий стол для помощи коллегам и клиентам. Сообщите ID своего компьютера — и тот, кому вы
доверяете, увидит ваш экран и сможет помочь.

• Подключение по 9-значному ID, через интернет и в локальной сети
• Ничего не происходит без вашего согласия: каждое подключение нужно разрешить, управление мышью и клавиатурой —
  отдельное решение, его можно отозвать в любой момент
• Код проверки на обоих экранах подтверждает, что соединение никто не перехватил
• Видео сжимается видеокартой: плавная картинка при малой задержке
• Соединение напрямую или через защищённый сервер, если прямой путь закрыт
• Интерфейс на узбекском, русском и английском

### O‘zbekcha

**Nomi:** Tez Connect

**Qisqacha:** Kompyuterga ID orqali masofadan ulanish: ekran va boshqarish, har bir ulanishga rozilik bilan.

**Tavsif:**
Tez Connect — hamkasblar va mijozlarga yordam berish uchun masofaviy ish stoli. Kompyuteringiz IDsini ayting —
siz ishongan odam ekraningizni koʻradi va yordam bera oladi.

• 9 xonali ID orqali internet va mahalliy tarmoqda ulanish
• Roziligingizsiz hech narsa boʻlmaydi: har bir ulanishga ruxsat berish kerak, sichqoncha va klaviaturani
  boshqarish — alohida qaror, uni istalgan vaqtda bekor qilish mumkin
• Ikkala ekrandagi tekshirish kodi ulanishni hech kim ushlab qolmaganini tasdiqlaydi
• Video videokarta yordamida siqiladi: kichik kechikish bilan silliq tasvir
• Toʻgʻridan-toʻgʻri yoki toʻgʻri yoʻl yopiq boʻlsa, himoyalangan server orqali ulanish
• Interfeys oʻzbek, rus va ingliz tillarida

### English

**Name:** Tez Connect

**Short description:** Remote access to a computer by its ID: screen and control, with consent for every connection.

**Description:**
Tez Connect is a remote desktop for helping colleagues and customers. Tell someone you trust your computer's ID and
they can see your screen and help.

• Connect by a 9-digit ID, over the internet and on the local network
• Nothing happens without your consent: every connection must be allowed, and mouse and keyboard control is a
  separate choice you can withdraw at any time
• A verification code on both screens confirms that nobody intercepted the connection
• Hardware video encoding: a smooth picture with low delay
• Direct connection, or through a secure relay when the direct path is blocked
• Interface in Uzbek, Russian and English

**Скриншоты:** 1366×768 или больше, от 1 до 10 штук — главная, запрос на подключение, сеанс с кодом проверки,
история, настройки. Можно взять из `tezconnect.uz/src/assets/screens/` и добавить окно запроса и сеанс.
