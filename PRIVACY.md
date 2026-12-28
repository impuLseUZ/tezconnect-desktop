# Privacy

What Tez Connect sends, to whom, and why.

## To the Tez Connect server (go.tezconnect.uz)

| Data | Why |
|---|---|
| The computer name (or the name set in Settings), Windows version, Tez Connect version, platform; the server assigns a device ID and the Remote ID | Registration, so others can find this computer by its ID and see whom they connect to |
| Online status, the "allow incoming connections" setting | So connection requests reach this computer only when it accepts them |
| Session requests and answers, WebRTC session descriptions and network candidates (IP addresses and ports) | To set up the connection between the two computers |
| Session start, end and connection type (direct or relay) | The session record on the server |

The server does not receive the screen picture, the mouse and keyboard input, the clipboard or any files: these go directly
between the two computers, encrypted (DTLS-SRTP), or through the TURN relay, which forwards the encrypted packets
without being able to read them.

## To the website (tezconnect.uz)

The program reads `https://tezconnect.uz/download/latest.json` to learn about new versions. The request carries
the program version and the platform in its User-Agent, nothing else. Copies installed from the Microsoft Store do
not make this request.

This check runs at start and once a day. Turn it off in Settings → About → "Check for updates automatically";
then the program asks only when you press "Check".

A copy installed on Windows can also download a newer version from the same website and install it, with the same two
facts in the request. It does so when you press "Update", or by itself while the window is closed; the second is turned
off in Settings → About → "Install updates automatically".

The installer shows this summary before it installs anything (`src-tauri/installer/NOTICE.txt`).

## Kept on this computer

Settings, connection history and logs stay on the computer (see the paths in [README.md](README.md)). Logs do not
contain TURN passwords, the login token or the access password. If you set an access password, only a value to check
it against is kept (`access-password.dat`, encrypted; in the Keychain on a Mac; on Linux in a file only you can read), not the password. Nothing is sent to us automatically from them; a person may copy them
from the Log page to send them to support.

## The other side of a session

With access by password on, a computer that asks to connect by your ID learns this computer's IP addresses and program
version before the password is entered; without it, only after you allow the connection.

The person you connect to, or who connects to you, sees your screen (as the host) and your computer's name and
Remote ID. With mouse and keyboard control allowed, the viewer can use your computer until you withdraw it or
end the session. During that time text copied on either computer is shared with the other one, and both sides can send
files, which are saved to the `Tez Connect` folder in Downloads. Each of these can be turned off in Settings → Security.
