# Установка видеосоединения через сервер (ICE, STUN, TURN)

Как Tez Connect находит путь для видео между двумя компьютерами при сеансе через go.tezconnect.uz.
Сигнализация (offer/answer, кандидаты) идёт через WebSocket сервера, видео — напрямую или через TURN-ретранслятор
coturn на том же сервере. В LAN-режиме, без сервера, всё по-прежнему: кандидаты только локальные и приходят внутри SDP,
см. [NETWORK.md](NETWORK.md).

## Кто что делает

| Сторона | Движок | Кандидаты |
|---|---|---|
| Хост (тот, кого смотрят) | str0m (Rust) | собирает сам: `webrtc::host`, `webrtc::stun`, `webrtc::turn` |
| Зритель | `RTCPeerConnection` WebView2 | собирает Chromium по `ice_servers` от сервера |

Offer всегда создаёт хост, отвечает зритель (схема из §7.1 серверного handoff). ICE restart тоже начинает хост.

## Сбор кандидатов на хосте

Сразу после «Разрешить» хост получает в `session.accept` свой список `ice_servers` и:

1. **Отправляет offer немедленно** — в нём host-кандидаты всех локальных адресов (UDP-сокет на каждый адрес).
2. **Параллельно, в фоне:**
   - **STUN** (srflx — внешний адрес за NAT). Binding-запрос с каждого ICE-сокета на все адреса `stun:`-сервера.
     Повторы через 0,5 / 1 / 2 с, общий бюджет 4 с. Ответ отличается от входящих ICE-пакетов по transaction id.
   - **TURN-relay** (собственный, см. ниже) по трём транспортам одновременно:
     `turn:…:3478?transport=udp`, `turn:…:3478?transport=tcp`, `turns:…:5349?transport=tcp` (TLS, проверка сертификата и
     имени `go.tezconnect.uz`).
3. **Каждый найденный кандидат досылается** через `session.ice_candidate` (trickle) сразу, как появился. Когда STUN
   и все TURN-попытки закончились (или прошло 8 с) — `session.ice_complete`.

Если STUN не ответил, внешний адрес берётся из XOR-MAPPED-ADDRESS ответа TURN Allocate по UDP: allocation по UDP
выделяется с тех же ICE-сокетов, поэтому это та же NAT-привязка. Если внешнего адреса нет ни от STUN, ни от TURN, в журнале
предупреждение «no public address found».

### TURN-клиент хоста (`webrtc::turn`)

str0m не умеет TURN, поэтому клиент свой, компактный, рядом с STUN-кодом:

| Модуль | Что делает |
|---|---|
| `codec` | сообщения STUN/TURN, атрибуты, MESSAGE-INTEGRITY (long-term: ключ = MD5(username:realm:password)), FINGERPRINT, ChannelData, разбор `turn:`/`turns:` |
| `crypto` | MD5 и HMAC-SHA1 из Windows CNG, CRC-32 — без новых зависимостей |
| `framing` | деление потока TCP/TLS на сообщения: длина из заголовка, ChannelData выровнены до 4 байт, сообщение может прийти частями |
| `allocation` | автомат одного allocation без ввода-вывода: Allocate → 401 → повтор с ключом; 438 (stale nonce) → повтор с новым nonce; Refresh до истечения LIFETIME; CreatePermission на IP каждого кандидата зрителя (раз в 4 мин; 403 на частные адреса — молча); ChannelBind для активных пиров (продление раз в 9 мин), до привязки — Send/Data indication; при завершении — Refresh с LIFETIME=0 |
| `transport` | задачи ввода-вывода TCP и TLS (`tokio-rustls`, корни Mozilla); очередь записи ограничена — видео при перегрузке теряется, а не копит задержку |

UDP-relay выделяется с самих ICE-сокетов (не более двух): входящие ChannelData и TURN-ответы отличаются по первому байту
и методу. Из TCP и TLS остаётся тот, что выделился первым, второй сразу освобождается. Relay-кандидат подаётся в str0m как
`Candidate::relayed`; пакеты, которые str0m отправляет с relay-адреса, заворачиваются в TURN, входящие Data/ChannelData
подаются в str0m с адресом пира как источником и relay-адресом как получателем.

## Зритель (WebView2)

Через сервер зритель работает в trickle-режиме:

- answer отправляется сразу, без ожидания сбора;
- каждый `onicecandidate` → `session.ice_candidate` (кандидаты с адресом `*.local` не отправляются — хост их не разрешит);
  конец сбора → `session.ice_complete`;
- кандидаты хоста применяются через `addIceCandidate`; пришедшие раньше offer (в том числе во время применения нового
  offer при restart) держатся в буфере.

## Повторная попытка (ICE restart)

Хост делает restart (новые ufrag/pwd, новый offer; зритель отвечает новым answer):

- соединение не установилось за 13 с после answer;
- соединение было, но пропало дольше 10 с (`RECONNECT_GRACE`).

Не больше 2 попыток. До первого соединения всё укладывается в 43 с от согласия: сервер завершает сеанс без
`session.connected` через 45 с (`negotiation_timeout`). При restart живые relay сохраняются; заново собирается только
то, чего нет (srflx, relay).

Зритель при `failed` через сервер не завершает сеанс сразу, а ждёт новый offer до 16 с; при `disconnected` — до 40 с.

## Продление TURN-ключей

Ключи живут 6 ч (срок — первое поле username). На 80 % срока зритель, а через 30 с после него хост берут новый список
через `GET /api/v1/ice-servers?session_id=…`. Зритель применяет его (`setConfiguration`). Хост, если соединение идёт
через relay (с любой стороны), делает restart с новыми allocations; старые освобождаются. Видео при этом может
прерваться на 1–3 с — раз в ~5 ч.

## Журнал (что смотреть при разборе)

| Строка | Где | Смысл |
|---|---|---|
| `host candidates` / `relay-only mode` | хост | локальные адреса в offer |
| `gathering candidates stun=… turn=[udp, tcp, tls]` | хост | начало раунда сбора |
| `public video connection candidate … source=STUN/TURN` | хост | найден внешний адрес |
| `TURN relay ready transport=… relay=…` | хост | allocation выделен |
| `TURN relay failed transport=… code=…` / `cannot reach the TURN server` | хост | allocation не выделен (401, 403, 437, 438, 486, 508…) или нет соединения |
| `candidate gathering finished host=… srflx=… relay=[…]` | хост | итог раунда |
| `local candidate sent` / `viewer candidate received` | хост | trickle |
| `viewer answer received count=… candidates=[…]` | хост | что прислал зритель |
| `selected candidate pair path=relay … → srflx …` | хост | выбранный путь |
| `ICE state …`, `ICE restart attempt=1 of=2` | хост | состояние и повторы |
| `host offer received` / `host restarted ICE: new offer` | зритель | offer и restart |
| `answer sent to the host`, `local candidate sent`, `host candidate received` | зритель | trickle |
| `viewer UI: answer ready revision=… offer_seen_at=… took_ms=…` | зритель | когда интерфейс увидел offer и сколько WebView2 готовил answer; разрыв между строкой Rust `host offer received` и `offer_seen_at` — задержка доставки в интерфейс |
| `video connection established connection_type=…` | зритель | `Direct` или `Relay` |

Журнал можно посмотреть и скопировать в самой программе: пункт «Журнал» в боковом меню.

Пароли TURN не пишутся. Username (в нём UUID устройства) тоже: в журнале только срок действия (`expires`).

## Скрытые настройки для тестов

Переменные окружения перед запуском `tezconnect.exe`, по умолчанию выключены:

| Переменная | Действие |
|---|---|
| `NEXDESK_HOST_RELAY_ONLY=1` | хост не предлагает host и srflx — только свои relay |
| `NEXDESK_VIEWER_RELAY_ONLY=1` | зритель с `iceTransportPolicy: "relay"` |

## Ограничения

- **relay ↔ relay не работает.** coturn с запретом пересылки на собственный публичный адрес сервера (`denied-peer-ip`) отбрасывает пару
  «relay хоста ↔ relay зрителя». ICE должен найти другую пару: relay одной стороны ↔ host/srflx другой. Если
  у обеих сторон нет публичного адреса (оба режима «только relay» или обе стороны в сети сервера), соединения не будет —
  это решение на стороне сервера.
- **Частные адреса через relay недоступны.** CreatePermission на 10/8, 172.16/12, 192.168/16, 100.64/10 и т. п. получает 403;
  хост такие адреса через relay даже не пробует.
- **Локальная сеть сервера.** Компьютеры, которые видят сервер через hairpin NAT без подмены адреса, получают от STUN
  частный адрес. Хост из этой сети доступен снаружи только через свой relay; зритель из этой сети подключается к внешнему
  хосту через свой relay ↔ srflx хоста.
- **Только IPv4.** Relay выделяется только IPv4 (так настроен coturn).
- **Relay по TCP/TLS** — это только путь до сервера; между сервером и пиром трафик всё равно UDP (RFC 6062 не используется).
