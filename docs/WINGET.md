# winget

Через winget (Windows Package Manager) Tez Connect ставится одной командой:

```powershell
winget install TezConnect.TezConnect
```

winget принимает установщик без подписи: перед публикацией Microsoft проверяет его антивирусом и пробной установкой.
Учётная запись Microsoft не нужна, достаточно GitHub.

## Файлы

`packaging/winget/manifests/t/TezConnect/TezConnect/<версия>/` повторяет путь в репозитории
[microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs):

| Файл | Что в нём |
|---|---|
| `TezConnect.TezConnect.yaml` | версия пакета и основной язык описания |
| `TezConnect.TezConnect.installer.yaml` | ссылка на установщик в GitHub Releases, его SHA-256, тип `nullsoft` (NSIS), установка для текущего пользователя |
| `TezConnect.TezConnect.locale.en-US.yaml` | описание на английском (основное), ссылки на сайт, лицензию и политику конфиденциальности |
| `TezConnect.TezConnect.locale.ru-RU.yaml`, `…uz-Latn-UZ.yaml` | описание на русском и узбекском |

`AppsAndFeaturesEntries` совпадает с записью в «Установленных приложениях», которую делает установщик Tauri: имя
`Tez Connect`, издатель `tezconnect`, ключ удаления `Tez Connect`. По ней winget узнаёт уже установленную
программу, в том числе скачанную с сайта, и обновляет её.

## Новая версия

1. Выпуск `vX.Y.Z` опубликован на GitHub, установщик `Tez.Connect_X.Y.Z_x64-setup.exe` прикреплён.
2. Скопировать папку прошлой версии в `packaging/winget/manifests/t/TezConnect/TezConnect/X.Y.Z/`.
3. Во всех файлах заменить `PackageVersion`. В `installer.yaml` заменить `InstallerUrl`, `ReleaseDate` и
   `InstallerSha256`. Хеш — из GitHub:

   ```powershell
   gh api repos/impuLseUZ/tezconnect-desktop/releases/tags/vX.Y.Z --jq '.assets[] | [.name, .digest] | @tsv'
   ```

   В `locale.en-US.yaml` заменить `ReleaseNotesUrl`.
4. Проверить:

   ```powershell
   winget validate --manifest packaging\winget\manifests\t\TezConnect\TezConnect\X.Y.Z
   ```

5. Отправить pull request в `microsoft/winget-pkgs` с папкой `manifests/t/TezConnect/TezConnect/X.Y.Z/` (через свой
   форк). В первом pull request бот попросит принять Microsoft CLA, это делает владелец аккаунта GitHub.
6. Проверка у Microsoft: автоматическая (антивирус, пробная установка), потом человек. Обычно от нескольких часов до
   нескольких дней. Если бот повесит метку с ошибкой, исправить файлы в той же ветке.

Старые версии в winget-pkgs не удаляются: каждая версия — отдельная папка.
