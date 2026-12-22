# Project TerraLink — Off-Grid P2P Emergency & Local Communication

Zero-internet peer-to-peer text and voice messaging, group chats, multi-hop mesh relay, a mailbox for people who are
away, and full-duplex / push-to-talk voice (1:1 and group, up to 3 hops) over local
wireless networks (shared Wi-Fi/LAN, mobile hotspot, Android Wi-Fi Direct group), with Bluetooth LE links when there
is no Wi-Fi and Meshtastic LoRa radios for kilometre range. People you trust can make each other's devices sound with
[Ring and SOS](#ring-and-sos-from-110), and [Quick Share](#quick-share-from-100) sends files and whatever you copied to any
nearby device, with or without TerraLink. See [PRD.md](PRD.md).

```
core-rust/   Rust engine shared by all three apps (UniFFI bindings + real-time C audio ABI)
quickshare/  Quick Share: files, text and links, separate from the messenger (no TerraLink identity, peers or ports)
android/     Kotlin + Jetpack Compose app, AAudio C++ bridge, foreground service
macos/       Swift + SwiftUI app (macOS 12+), AVAudioEngine, CoreBluetooth
windows/     Tauri 2 app for Windows 10/11: Rust shell linking the core directly, Svelte UI in Windows 11 style
```

## What the core does

| Area | Implementation |
|---|---|
| Identity | Ed25519 identity key + X25519 Noise static key in `identity.key` (0600). PeerID = BLAKE2s(ed25519 pub)[..16] |
| E2EE | `Noise_XX_25519_ChaChaPoly_BLAKE2s` per peer; the handshake payload signs the Noise static key with the Ed25519 key, so a PeerID cannot be impersonated. 64-message replay window |
| Mesh | MessagePack envelopes (128-bit id, TTL 5, LRU-1024 dedupe, fewer repeats in crowds), distance-vector routing (“Direct / N Hops”; at equal hops a Wi-Fi neighbour beats a Bluetooth one), routed handshakes, encrypted delivery and read receipts, store-and-forward outbox with retry/back-off. Queued messages go out as one batch (up to 16 messages, 24 KB) and are resent at once when a peer is reached a new way |
| Emergency channel | Ed25519-signed broadcast flooded through the mesh |
| Ring and SOS | End-to-end encrypted start, state and stop messages between trusted peers, routed like a ping and never queued; the siren and ring tone are generated in `alerts.rs`, so every app sounds the same |
| Voice messages | Opus 16 kHz mono, 12 kbps, 20 ms frames, up to 60 s (about 90 KB), sent end-to-end encrypted in 16 KB parts that are put back together, acknowledged and retried like a text message |
| Mailbox | A message for someone who is away is sealed to their identity key (X25519 from their Ed25519 key, XChaCha20-Poly1305) and signed by the sender, then left with up to two reachable devices, which hand it over when the recipient comes back |
| Groups | A 32-byte group key per group, given to members pairwise inside their Noise sessions; messages sealed with XChaCha20-Poly1305 under that key, signed by the sender's Ed25519 key, and flooded like the Emergency Channel. The key changes whenever a member is added, leaves or is removed. From 1.3.0 members confirm messages to their sender with the same encrypted receipts as in direct chats |
| Carried messages | Signed emergency broadcasts (6 hours) and sealed group messages (24 hours) kept by each device and exchanged when two 1.2.0 devices meet (`carry.rs`): each names the ids it has, and the other asks for what it misses |
| Transport | Persistent pooled TCP links (length-prefixed frames) for control/chat; BLE L2CAP links with the same frames when no IP path exists; Meshtastic LoRa radios (fragmented, deflated frames) for kilometre range; voice as raw UDP over IP, or as link frames ahead of other traffic over Bluetooth |
| Discovery | UDP beacon to multicast `239.255.44.60:44600` on every IPv4 interface + subnet broadcast, every 2 s for 30 s after startup, a network change or a new neighbour, then every 5 s (Emergency) or 30 s (Eco); BLE beacon for out-of-band IP/port exchange; manual “connect by address”. A stopping device says goodbye, so it leaves peer lists at once |
| Voice | Opus 16 kHz / 20 ms with in-band FEC: 20 kbps over Wi-Fi, 16 kbps over Bluetooth or relays, 10 kbps (two frames per packet) on Bluetooth Long Range or a congested link; 12-byte header `[session u32][seq u32][ts u32]`; per-call ChaCha20-Poly1305 keys derived from the Noise handshake hash; relayed packets carry a 34-byte routing header in front and stay end-to-end encrypted; reorder jitter buffer (40–100 ms) decoding at playout with FEC/PLC; up to 5 streams mixed for group calls; lock-free SPSC rings, no allocation on the audio thread |
| Storage | SQLite (bundled) in WAL mode, 1 MB page cache, message status (Pending → Sent or In a mailbox → Delivered → Read, or Failed), when each message was sent, received, delivered and read, and how it arrived; unread counts that survive a restart, paged history and search |
| Shared UI rules | `labels.rs` works out what both apps show about a peer (route kind, whether it can be called, distance, signal, route, battery, sound and beacon labels) and hands it over in `PeerInfo.status`, so Android, the Mac and Windows always agree |

## Prerequisites

- Rust via rustup (`/opt/homebrew/opt/rustup/bin` is picked up automatically by the build scripts)
  `rustup target add aarch64-apple-darwin x86_64-apple-darwin aarch64-linux-android armv7-linux-androideabi`
- `cargo install cargo-ndk`
- Android SDK with NDK `28.2.13676358` and CMake `3.22.1`; JDK 17–21 (e.g. `brew install openjdk@21`)
- Xcode + `brew install xcodegen`

## Build & run

### Rust core: tests and two-node CLI
```bash
cd core-rust
cargo test                                  # unit tests + in-process mesh, voice, batching and failover tests
cargo run --release --bin cli_test -- --name Alpha --port 45101
cargo run --release --bin cli_test -- --name Bravo --port 45102 --tone 440   # 2nd terminal
# commands: /peers /all MSG /dm PEER MSG /call PEER [ptt] /accept /hangup /ptt on|off /stats /connect IP:PORT
#           /battery N [charging] /sound on|vibrate|silent|dnd [VOL] /net MODE /details PEER /verify PEER
#           /known /block PEER /unblock PEER /trust PEER /untrust PEER /trustedonly on|off /flood PEER N
```

### Android
```bash
cd android
export JAVA_HOME=/opt/homebrew/opt/openjdk@21
./gradlew installDebug          # builds Rust (cargo-ndk), UniFFI Kotlin bindings, AAudio bridge, app
./gradlew assembleRelease       # per-ABI APKs in app/build/outputs/apk/release/
```
Gradle runs `cargoNdkBuild` and `uniffiKotlin` before `preBuild`; ABIs are set by `terralink.abis` in
`gradle.properties`. The release build is signed with the debug key; replace it before distribution.

### macOS
```bash
cd macos
xcodegen generate               # regenerates TerraLink.xcodeproj from project.yml
open TerraLink.xcodeproj        # Run; the pre-build phase calls build_rust.sh
./package_dmg.sh                # universal Release app -> dist/TerraLink.dmg
```

*Open at login* (Settings) starts TerraLink when you log in to the Mac. It needs macOS 13 or later.

### Windows
The Windows app keeps the Mac app's layout (devices sidebar, chat pane, dialogs, call screen) in Windows 11 style:
Mica window, Fluent controls, light and dark mode and the system accent colour. It is one portable `TerraLink.exe`;
there is no installer. Data lives in `%LOCALAPPDATA%\TerraLink`.

```bash
cd windows
npm install
npm run dev                     # UI only, in a browser, against a built-in mock backend
npm run tauri dev               # the real app (on Windows; needs CMake on PATH for Opus)
npm run tauri build -- --no-bundle   # src-tauri/target/release/TerraLink.exe
```

The shell (`windows/src-tauri`) links `core-rust` with its `serde` feature and implements the core's event
handler itself; there is no generated binding layer. Windows parts:
- call audio through WASAPI (cpal), resampled to the core's 16 kHz;
- network changes from `NotifyIpInterfaceChange`;
- battery from `GetSystemPowerStatus`, sound from the default speaker's volume and mute;
- toasts with Answer and Decline for calls, a tray icon (closing the window keeps TerraLink running);
- *Open at login* (Settings) starts TerraLink with Windows, in the tray without its window;
- location from Windows location services, for *Share my location* in the Emergency Channel;
- the Bluetooth beacon: Windows scans for TerraLink beacons and advertises its own through a GATT service
  (Windows 10 2004 or later, on adapters with the peripheral role; otherwise it only listens);
- LoRa radios: a Meshtastic board over Bluetooth, found and paired from *Settings › Long range* (enter the
  radio's PIN when asked; boards without a screen use 123456), plus pinned sites;
- the mesh map, diagnostics and a setup check (network, Windows Firewall rule, Bluetooth, microphone,
  notifications, location), shown once on first run and later from *Settings › Troubleshooting*;
- in-app updates: TerraLink checks GitHub Releases at most every 24 hours (it can be turned off), downloads the new
  exe next to the running one and restarts into it.

Limits:
- Messages travel over Wi-Fi, Ethernet, hotspot, Wi-Fi Direct and LoRa only. Windows has no public API for
  Bluetooth LE L2CAP channels, so it cannot carry messages over Bluetooth itself; its beacon says so, and phones
  and Macs reach it over the network instead.
- The exe is unsigned. SmartScreen warns the first time: choose *More info › Run anyway*.
- When Windows Firewall asks, allow TerraLink on **Private** networks, or nearby devices can't reach it.
- Location needs *Settings › Privacy & security › Location › Let desktop apps access your location*.

### CI (GitHub Actions)

`.github/workflows/build.yml` runs on every push and pull request:
- Rust core tests on Linux and Windows;
- Android APKs on Linux (arm64-v8a and armeabi-v7a);
- the universal macOS DMG on macOS;
- the portable Windows exe on Windows (`TerraLink-<version>-windows-x64.exe`).

Builds are attached to each run as artifacts. Pushing a tag that matches the app version (for example `v0.4.1`)
also publishes a GitHub Release with the APKs, DMG and exe.

- **Android signing:** APKs are signed with the release key from the `ANDROID_KEYSTORE_BASE64`,
  `ANDROID_KEYSTORE_PASSWORD` and `ANDROID_KEY_ALIAS` secrets. Local release builds use the same key through
  `~/.terralink-signing/keystore.properties` or `android/keystore.properties` (git-ignored). Without a key they
  fall back to the debug key. Keep a backup of the keystore: Android only installs updates signed with the same key.
- **macOS signing:** CI builds are ad-hoc signed, so macOS warns the first time. Right-click the app, choose
  *Open*, or run `xattr -dr com.apple.quarantine /Applications/TerraLink.app`. Signing and notarizing need a
  Developer ID certificate.
- **Windows signing:** the exe is unsigned, so SmartScreen warns the first time: *More info › Run anyway*.

### Updates

All three apps check the latest GitHub Release
([nullifye/terralink](https://github.com/nullifye/terralink/releases)) when they open, at most every 24 hours.
You can turn this off in Settings, or check by hand (Settings, or *TerraLink › Check for Updates…* on the Mac). The
check is one plain HTTPS request to the GitHub API, and nothing about you or your peers is sent. Off-grid it fails
silently; messaging never needs internet.

- **Android:** a banner on the home screen and an Updates section in Settings.
  - *Download* fetches the APK for the phone's CPU (arm64-v8a or armeabi-v7a) into the app cache and checks its
    package name and version.
  - *Install* opens the system installer. The first time, Android asks you to allow TerraLink to install apps.
  - Android only accepts an update signed with the same release key as the installed app.
- **macOS:** an *Update* button in the toolbar, and an Updates row in Settings.
  - The DMG is downloaded to Downloads.
  - *Quit & Open Installer* opens it. Drag TerraLink onto Applications and choose Replace. The app is sandboxed,
    so it can't replace itself.
- **Windows:** an *Update* button at the top of the sidebar, and an Updates section in Settings.
  - The new exe is downloaded next to the running one (or to Downloads if that folder isn't writable).
  - *Restart to update* swaps it in (the old exe is kept as `.exe.old` until the new one starts) and restarts
    TerraLink.

Publishing an update: bump the versions (Android `versionName`/`versionCode`, macOS `MARKETING_VERSION`/
`CURRENT_PROJECT_VERSION`, the core crate, and Windows `version` in `windows/package.json`,
`windows/src-tauri/Cargo.toml` and `windows/src-tauri/tauri.conf.json`), commit, then `git tag vX.Y.Z && git push origin vX.Y.Z`. CI builds and
publishes the release, and the apps find it on their next check.

## Using it off-grid

- **Same Wi-Fi / hotspot:** devices find each other automatically within one beacon interval (5 s Emergency mode,
  30 s Eco mode).
- **No router at all (Android):** Nearby → Wi-Fi Direct → *Host group*. The phone shows a `DIRECT-TL-xxxx` network
  and its password. Other phones, Macs and PCs join it from their normal Wi-Fi menu, and discovery then works as above.
  Another Android phone can also use *Find hosts* to join over Wi-Fi Direct.
- **Discovery blocked** (client isolation, filtered multicast): use **+ / Connect by address** with the peer’s IP
  and port 45001.
- **No Wi-Fi at all, Bluetooth on:** messages and calls still work over Bluetooth links (see below).
- **Kilometres apart:** see [Reaching 5 km](#reaching-5-km).
- Voice calls and walkie-talkie reach up to 3 hops over Wi-Fi or Bluetooth (never LoRa), when every device on the
  way runs 0.7.0 or later. Text messages travel up to 5 hops.
- **Network changes** (joining Wi-Fi, starting a hotspot, losing a network) are picked up within about a second,
  and the device beacons fast for half a minute so others find it quickly.

## Running in the background (Android)

- The radio runs in a foreground service with a status-only notification ("Connected to 3 peers · Wi-Fi"). It has no
  Stop button, so it can't be stopped by accident: use *Settings › Stop radio & quit*. After that it stays off until
  TerraLink is opened again.
- Otherwise it starts again by itself after Android or the phone closes it, after an app update and, unless *Settings ›
  Start after reboot* is off, after a reboot. A check every 10 to 20 minutes (phones may delay it) starts it if it was found stopped. *Force
  stop* in the phone's settings can't be undone this way: open TerraLink again.
- **Emergency mode** keeps the processor awake, so peers can reach the phone with the screen off; this costs battery.
  In **Eco mode** the phone sleeps with the screen off and wakes for activity and that check, so peers may lose
  it in between and messages can arrive late. Below 15 % battery Emergency works like Eco until 20 % or charging.
- Both need battery optimisation turned off for TerraLink; the home screen shows a banner when it isn't. Xiaomi, OPPO,
  realme, OnePlus, vivo, Huawei, Honor and Samsung phones have a setting of their own too: Setup Check shows the steps.
  If such a phone stops TerraLink anyway, the steps show again the next time it's opened. A stopped app can't start
  itself again, so until then it can't send, receive or pass on messages.
- Diagnostics lists the service's starts and stops, why Android ended the app, and how much the processor slept.

## Setup check and diagnostics

- **Setup Check** lists what TerraLink needs, what is ready and what is missing, each with a button that opens the
  right system setting or asks for the permission. It appears once after setup (and once after updating from a build without it),
  then from Settings › Troubleshooting (Android and Windows) or *Help › Setup Check…* (Mac).
  - Android: Wi-Fi, Bluetooth, Nearby devices (Location on Android 11 and older), location services (Android 11 and
    older), microphone, notifications, and battery optimisation, which can pause TerraLink with the screen off.
  - Mac: network, Bluetooth, microphone and notifications.
  - Windows: network, the Windows Firewall rule for TerraLink on Private networks, Bluetooth, microphone,
    notifications and location.
  - All three say whether loud alerts (Ring and SOS) can sound on this device.
- **Diagnostics** (Settings › Troubleshooting › Diagnostics on Android and Windows, *Help › Diagnostics…* or ⌥⌘D
  on the Mac)
  show each peer's route in words, when it was last heard, its signal and round trip, queued messages, link
  restarts and failed connects, plus recently lost peers and why they left. Copy or share the report when a device
  can't see another.

## Messages

- **Status marks** on your messages, short to tall from left to right: a clock while queued, `/` sent, `//`
  delivered (green), `///` read (blue), or a red mark when delivery failed. A tray means *In a mailbox*: the
  recipient is away and another device keeps the message for them (see [Mailbox](#mailbox-for-people-who-are-away)).
  In groups the marks count members (see [Groups](#groups)).
- **Read receipts** are sent when you open a chat. They go only to devices on 0.5.3 or later (1.3.0 for groups), and
  you can turn them off in Settings (Privacy); then you don't send any, in direct chats or groups.
- **Retry:** long-press (Android) or right-click (Mac, Windows) a failed message and choose *Retry*. It gets a fresh 12
  attempts over 24 hours.
- **History and search:** a chat opens with its newest 200 messages; *Show earlier messages* loads more. The search
  button (⌘F on the Mac, Ctrl+F on Windows) finds messages in the open chat; picking a result jumps to it and highlights it.
- **Unread counts** are stored with the messages, so they survive a restart. They show inside the chat bubble in the
  Nearby list. Missed calls count too; message requests and blocked peers never do.
- **Delete and cancel:** long-press or right-click a message and choose *Delete*. On a message still waiting to go
  out it reads *Cancel sending*, and the message is never sent, unless it is already in another device's mailbox,
  where it can't be called back. *Delete chat*, at the end of a person's or group's info page, clears the whole
  conversation on this device. The Emergency Channel has no info page, so there it is in the chat's menu.
- **Message info:** *Info* in the same menu shows when the message was sent, received, delivered and read, how many
  hops it took, the link it arrived on (for example *Bluetooth via Aisyah's phone* or *Wi-Fi, direct*), the signal
  of that link for Bluetooth and LoRa, the send attempts, and whether another device kept it and handed it over. For
  your own group messages it lists who has the message and who read it.
- **Days:** a label above each day's messages reads *Today*, *Yesterday* or the date, such as *29 December 2026*. The
  label of the day you are looking at stays at the top while you scroll.
- **Late messages** go where they belong by the time they were sent, not at the end of the chat.

## Voice messages

- With the message field empty, the send button becomes a microphone. Tap or click it to record, and send or cancel
  when done; recording stops and sends by itself at 60 s. Recording is off during a call.
- Voice messages work in direct chats and groups, over Wi-Fi and Bluetooth, relays included. They are not sent over
  LoRa, which is too slow for them: while the only route crosses a radio the message waits, and recording to such a
  peer says *Voice messages need a Wi-Fi or Bluetooth route*.
- The clip is Opus at 12 kbps (about 1.5 KB a second) with a 40-bar waveform for the bubble. It travels in parts of up
  to 16 KB inside the end-to-end encrypted session and appears once every part is in; a part that is lost is sent
  again with the next retry, like a text message.
- Both sides need 0.8.0 or later. In groups, members on older versions get the texts but not the voice messages.

## Mailbox for people who are away

- When someone you write to has been out of reach for a minute, TerraLink leaves the message with up to two other
  devices you can reach that run 0.8.0 or later. When the recipient comes within reach of one of them, it hands the
  message over, and the delivery mark comes back to you once you are in reach of the recipient again. Until then your
  message shows *In a mailbox*, and it keeps waiting for 7 days instead of failing after 24 hours. Your own device
  still tries to deliver it directly too; the recipient keeps whichever copy comes first.
- From 1.2.0 an SOS is left with other devices at once, without the minute's wait. A device that doesn't confirm within
  2 minutes is replaced by another, and one that refuses isn't asked again for an hour.
- This needs the recipient's identity key, which your device learns the first time you talk. A first message to
  someone you have never reached waits for them as before.
- **Privacy:** the message is sealed to the recipient's identity key and signed by you, so the devices holding it
  can't read or change it, and the recipient checks that it really came from you. Holders do see who it is from,
  who it is for, when it was left and its size.
- **Holding for others** is on by default (*Hold messages for others* in Settings). Turning it off deletes what this
  device keeps, including messages of groups it isn't in. Limits per device:

  | Limit | Value |
  |---|---|
  | One message | 20 KB (a voice message is kept as its parts) |
  | All mail kept | 8 MB; the oldest is dropped first |
  | From one sender | 100 messages, 1 MB |
  | For one recipient | 200 messages |
  | Kept for | 7 days |

- The idea comes from the propagation nodes of [Reticulum MeshChat](https://github.com/liamcottle/reticulum-meshchat).

## Groups

- **Create a group** from the chat list (*New group*): give it a name and pick members from your **trusted** peers. Up
  to 32 people. The creator is the group's admin: only they add, remove and rename; anyone can leave. When the admin
  leaves, the group ends for everyone.
- **Delete a group** from its info page: you leave it, and the group and its messages go from your device. It works even when the creator is gone for good, for example because they
  uninstalled TerraLink; nobody can be told of that, so the group stays until you delete it, and the other members can
  keep chatting. If the creator was only away, they hear that you left when they are back, and the group returns only
  if they add you again.
- **Keys:** each group has its own random key. The admin gives it to each member inside their end-to-end encrypted
  session, and sends it again every 30 s to members who haven't confirmed it, so someone out of range at the time
  gets it when they come back. Adding or removing a member, or a member leaving, switches the group to a new key. Former
  members can't read what follows, and new members can't read what came before. Messages sent with an earlier key are
  still read for 24 hours (10 minutes before 1.2.0).
- **Delivery:** group messages are flooded through the mesh like the Emergency Channel. From
  1.2.0 a member who was away gets the messages of the last 24 hours from any nearby device that has them (see
  [Carried messages](#carried-messages-from-120)); on older versions they miss them. Relays forward
  them without being able to read them. Only devices on 0.7.0 or later relay group messages; older neighbours are
  skipped, so they never see a frame they don't understand.
- **Who has it (from 1.3.0):** your own messages show `/` with a count, such as *4 of 6*, until every member has them,
  then `//`, and `///` when every member has read them. *Info* on a message lists each member: *Read* or *Delivered*
  with the time, *Not confirmed yet*, or *Needs TerraLink 1.3.0*. The count covers the members at the time of
  sending. Messages sent before the update have no marks.
- **How members confirm:** each member's device sends the sender an end-to-end encrypted receipt 1 to 5 seconds after a
  message arrives, with several messages in one receipt. If the sender is out of reach, it waits for up to 7 days. Receipts
  never go over LoRa. A member who turned off read receipts still shows as *Delivered*, and one who blocked you as
  *Not confirmed yet*.
- **Authenticity:** every group message is signed by its sender's identity key, and only current members' messages are
  shown.
- **Privacy:** relays see the group's random id, the key number and the sender's PeerID, but not the text or the
  group's name and members.

## Calls

- Full-duplex voice calls and push-to-talk walkie-talkie work over Wi-Fi (Wi-Fi, a hotspot or Wi-Fi Direct) and
  Bluetooth links, directly or **through up to 3 hops** (from 0.7.0). Over LoRa, or more than 3 hops away, the call
  buttons are disabled, and their hint says why.
- **Calls through relays:** voice packets get a small routing header and are passed on by the devices in between, which
  can't decrypt them. Each relay adds about 5–10 ms over Wi-Fi and 30–50 ms over Bluetooth. Every device on the way
  needs 0.7.0 or later; otherwise the hint reads *Calls through relays need TerraLink 0.7.0 or later on every device*.
  Relaying a call costs the devices in between some battery and bandwidth, like relaying messages. Bluetooth Long
  Range hops don't carry relayed calls.
- A call follows the route: when Wi-Fi arrives during a Bluetooth call the call moves to Wi-Fi, and back to Bluetooth
  when Wi-Fi goes, and a relayed call switches to a direct link when one appears. The call screen shows what carries
  it (*Via Wi-Fi*, *Via Bluetooth*, *Via Bluetooth Long Range*, *Via Wi-Fi · 2 hops*).
- A call whose peer has had no route for 10 s ends as *connection lost*. Devices on 0.7.0 send a small keepalive every
  500 ms even when quiet, so a relay that disappears also ends the call within 10 s.
- **Group calls** (call or walkie-talkie, from a group chat): the caller hosts. It rings up to 5 members it can reach
  and sends each one a mix of everyone else's voice, so members only need a route to the host, not to each other. A
  member who hangs up leaves the call; when the host hangs up it ends for everyone. The call screen lists who is in
  the call and, on walkie-talkie, who is talking. Voice between two members passes through the host's mix, which adds
  roughly 60–100 ms compared with a 1:1 call.
- The caller sees *Connecting…* until the other device rings, then *Ringing…* with a ringback tone (425 Hz, 1 s on,
  4 s off) until the call is answered, declined or cancelled. Devices before 0.5.2 don't report ringing; the caller
  then treats the invite reaching them as ringing.

## Ring and SOS (from 1.1.0)

Two buttons make other people's devices sound at full volume, even on silent, so that a person or a device can be
found. They work only between people who trust each other, with the same screens and wording on Android, the Mac and
Windows.

**Ring** is on a trusted person's info screen, beside Ping. Their device sounds for up to 60 seconds and shows who is
ringing it, with *Stop*. You see whether it is ringing, was stopped, can't sound or didn't answer, and can stop it
yourself.

**SOS** is on the main screen, under Emergency Broadcast. Hold the button for 3 seconds to send it.

- The devices of everyone you trust sound a siren for up to 2 minutes and show your location and distance, with
  *On my way*, *Call* and *Silence*.
- The same people get the chat message "SOS, I need help" with your location. It goes out at once; a location that
  isn't ready yet follows in a second message. Nothing is sent to the Emergency Channel.
- It stays active until you choose *I'm safe*, or for 2 hours, also if TerraLink restarts. Trusted people who come into
  range meanwhile are alerted too. Your screen shows how each person's device answered.

**Who can sound your device:** only people you trust, and never someone you blocked. Trust isn't automatically mutual,
so if they don't trust you, their device stays quiet and your app shows no answer, without saying why; an SOS message still
reaches them as a normal message or request. *Loud alerts from trusted people* in Settings turns the sound off:
Ring and SOS then arrive as ordinary notifications.

| The device is on | Android | Mac and Windows |
|---|---|---|
| Silent or vibrate | Sounds, as an alarm | Sounds: unmutes and raises the volume |
| Do Not Disturb | Sounds, unless its owner stopped alarms from sounding in it | Sounds |
| "Total silence" | Shows on screen only, and the sender is told | Doesn't exist |
| In a TerraLink call | Vibrates and shows on screen only | A short, quiet tone |
| Headphones connected | Sounds from the phone's own speaker | Sounds at half volume |
| Off, asleep, radio stopped or out of range | Can't sound | Can't sound |

The previous volume comes back afterwards, and the next time TerraLink starts if it was closed while sounding.

**Limits**
- This doesn't replace the emergency services. It reaches only TerraLink devices on your mesh.
- Both devices need 1.1.0 or later. People on older versions still get the SOS message, without the siren.
- An alert is never kept for later or left in a mailbox, so a device can't start ringing hours afterwards. The chat
  message is, as usual.
- A phone maker's battery limits can pause TerraLink and with it the alert: see Setup Check.

## Bluetooth-only mode

When no router, hotspot or Wi-Fi Direct group connects two devices but both have Bluetooth on, TerraLink links them
over Bluetooth LE. The status pill reads **Bluetooth only**, and such peers show an indigo Bluetooth icon.

- **What works:** end-to-end encrypted 1:1 chat with delivery and read marks, the Emergency Channel, and multi-hop relay. A
  Bluetooth hop and a Wi-Fi hop mix freely on one route, so a phone with only Bluetooth can reach the whole Wi-Fi mesh
  through a neighbour.
- **Calls (from 0.6.0):** full-duplex voice calls and walkie-talkie to a direct Bluetooth neighbour, encrypted the same
  way as over Wi-Fi. Voice frames go ahead of other traffic on the link, with a queue of 3 frames that drops the oldest,
  so delay stays low. Voice uses 16 kbps, and 10 kbps with two frames per packet when the link is on Long Range or
  can't keep up. While a call uses a link, Android asks for a fast connection interval; a Mac does too when the
  other device opened the link. Both devices need 0.6.0 or later; with an older one the hint reads *Bluetooth calls
  need TerraLink 0.6.0 or later on both devices*. From 0.7.0, calls also cross Bluetooth relays (see Calls).
- **Fallback only:** a Bluetooth link opens only when IP doesn't reach the peer, and closes once Wi-Fi has for 2 minutes.
  Up to 6 links at a time.
- **No pairing:** links are BLE L2CAP channels (connection-oriented, unencrypted at the Bluetooth layer; the Noise
  session encrypts everything). Each device advertises its channel number (PSM) in the BLE beacon, which grew from 11
  to 13 bytes. Builds before 0.4.6 ignore the extra bytes, so they still exchange addresses but can't form links.
- **Platforms:** Android 10 or later and macOS 12 or later. Android 8 and 9 stay Wi-Fi only. Windows has no public
  API for BLE L2CAP channels, so phones and Macs connect to a PC through Bluetooth GATT instead (from 1.2.1 on both
  devices). Two PCs can't link to each other, but a phone or Mac between them passes messages on. A PC whose Bluetooth
  can't announce itself only finds devices this way and reaches them over the network.
- **While a PC receives with Quick Share,** it may take turns announcing itself for Quick Share (10 s) and for TerraLink
  (6 s), because not every adapter can do both at once. Devices then take a little longer to find it.
- The platform only moves bytes. Framing, identification, spam limits, encryption, routing and the outbox are the same
  Rust code as over TCP.

## Quick Share (from 1.0.0)

A **Quick Share** button on the main screen sends files, pictures, copied text and links to any nearby device that speaks
Google's Quick Share, and receives them: Android phones without TerraLink, PCs with Google's Quick Share app, and other
TerraLink apps. It is separate from the messenger: it needs no TerraLink peer or contact, works with the radio stopped,
and uses none of TerraLink's identity keys, trusted or blocked lists, message database or ports. Others see this
device's name, which can be changed on the Quick Share screen. The screen has the same steps and wording on Android, the
Mac and Windows.

- **Send:** choose, drop, paste or share something, then pick a device, or let a phone scan the QR code. On a Mac the QR
  code is the reliable way to reach a phone, because a phone only shows up after a Bluetooth signal that Mac apps can't
  send.
- **Receive** is off by default. Turning it on makes this device visible for 10 minutes (up to an hour with *Add 10
  minutes*), or until it is turned off. Anyone on the same Wi-Fi or within Bluetooth range can then see its name.
- **Nothing arrives before you accept.** The Accept screen shows the device's name, what it wants to send and a 4-digit
  code to compare with the other screen. Files go to Downloads; names are cleaned, existing files are never overwritten,
  and free space is checked first. Up to 1,000 files of up to 4 GB each. An interrupted transfer is deleted and must be
  sent again.
- **Retry:** when sending fails, *Try again* sends the same items to the same device, or goes back to the device list if it
  is no longer visible. Later, *Retry* in Recent selects them again so you can choose a device. Both start from the
  beginning. A text can be retried only until the app closes, because it is never saved.
- **Speed:** files move in 64 KB chunks with reading, encryption and sending overlapping. A short history (file, device
  name, result) is kept apart from chats and can be cleared.
- **Encryption:** the UKEY2 key exchange and Quick Share's own encryption, as Google's apps use.
  `quickshare/` is MIT licensed and follows Google's Apache-2.0 sources; see
  [quickshare/NOTICE.md](quickshare/NOTICE.md).

### Copy and paste (from 1.1.0)

One **Paste** button takes whatever was copied. On the Mac and Windows, ⌘V and Ctrl+V on the Quick Share screen do the same.

| Copied | Sent as | On the other device |
|---|---|---|
| Files of any type | The files, up to 4 GB each | In Downloads |
| A picture or screenshot | On the Mac and Windows a PNG named *Copied picture* with the date and time; on Android the picture file as it was copied | In Downloads |
| A link | Text, up to 100 KB | Shown with **Open link** and **Copy** |
| Other text | Text, up to 100 KB | Shown with **Copy** |

- **From other apps:** Android's share menu; on the Mac *Send with TerraLink Quick Share* (files) and *Send Text with
  TerraLink Quick Share* in the Services menu, or drop it on the screen; on Windows, Explorer's *Send to* menu, or drop files.
- **Edit** changes a text before it is sent. Text copied out of a document loses its formatting: to keep it, copy the file.
- **Nothing is copied or opened by itself** on the receiving device. In another Quick Share app, that app decides.
- **Copied text is often a password,** so before Accept the other person sees only its length, or a link's website. Recent
  keeps the same, never the text, and it isn't written to the log or Downloads. Android keeps a received text in the
  app's private storage until *Done*, because it may close the app before anyone has read it.
- The clipboard is read only when you paste. A pasted picture is a temporary file until the app quits, so it can be sent again.

### Without a shared Wi-Fi (Android 10+ and Windows)

1. The devices find each other and agree over Bluetooth LE: keys, the 4-digit code and Accept, before any Wi-Fi changes.
   Windows has no public API for BLE L2CAP channels, so a PC talks to phones over Bluetooth GATT instead.
2. Text, links, and files up to 128 KB in total stay on Bluetooth. Larger ones move to a temporary password-protected Wi-Fi network
   that one of the devices makes, with the name and password sent over the encrypted Bluetooth connection. Up to 1 MB
   still goes over Bluetooth if no network is ready; anything larger stops with a clear message if none is ready within
   30 seconds, instead of crawling over Bluetooth.
3. Afterwards, or after a failure or cancel, the temporary network is removed and the PC goes back to its own Wi-Fi.

On Windows, the PC asks first before leaving its Wi-Fi (the internet may stop during the transfer), and the Accept
screen says so too. The PC's Wi-Fi must be **switched on**, but it doesn't need to be connected; if it is off, the app
says so and offers Wi-Fi settings.

An Android phone can be listed twice on other devices while TerraLink's Receive is on **and** the phone's built-in Quick
Share is visible too: two apps announce the same phone, and either entry works. The Receive screen suggests turning off
the built-in visibility.

### Limits

- **The Mac needs a shared Wi-Fi network,** or the phone's hotspot joined by hand, because Mac apps can't send the
  Bluetooth signal Quick Share uses.
- **Two computers need a shared Wi-Fi network.** Without one, a Windows PC shares only with phones.
- Transfers without a shared Wi-Fi may fail on some phones. Samsung phones use another Bluetooth method, which isn't
  included.
- **Receiving on Windows from a phone's built-in Quick Share is slower** without a shared Wi-Fi: that phone makes its
  network on 2.4 GHz (about 2–7 MB/s measured). TerraLink on Android makes it on 5 GHz where it can.
- When a phone's built-in Quick Share makes the temporary network, it turns off the connection's own encryption and
  relies on the network's password, which was sent over the encrypted Bluetooth connection. TerraLink never asks for
  this itself.
- A TerraLink call on the same device may be interrupted while the Wi-Fi changes.
- Some public Wi-Fi networks block devices from reaching each other.
- A phone using its built-in Quick Share must be visible to **Everyone**; *Contacts* and *Your devices* need a Google
  account.
- Google can change its protocol at any time, which could break this until TerraLink is updated.
- Files and text can't go together in one sending, and folders can't be sent.
- TerraLink 1.0.0 can receive files and pictures, but not text or links.
- Many Android file managers can't copy a file for other apps: use their share menu instead.
- Not included: a clipboard that syncs by itself, resuming a transfer, iPhone and AirDrop.

## Reaching 5 km

Phone radios alone reach about 100 m (Bluetooth) to 200 m (Wi-Fi) outdoors, and the mesh stops at 5 hops, so 5 km
needs one of these:

| Option | Range per hop | Carries | Needs |
|---|---|---|---|
| [LoRa radios](#lora-radios) | 2–10 km line of sight | Short encrypted text, slowly | A Meshtastic LoRa board at each end |
| [Long-range Wi-Fi bridge](#linking-sites-with-long-range-wi-fi-bridges) | 5–15 km with clear line of sight | Everything, voice included | A pair of point-to-point Wi-Fi radios on masts |
| [Bluetooth Long Range](#bluetooth-long-range) | Up to about 1 km in the open | Text, and voice at lower quality | Android phones with LE Coded PHY |

They mix with each other and with the normal mesh: a route can run phone → Wi-Fi → LoRa → Wi-Fi → phone.

## LoRa radios

A LoRa board running the open [Meshtastic](https://meshtastic.org) firmware becomes a TerraLink link. The phone, Mac
or PC connects to the board over Bluetooth; TerraLink sends its own end-to-end encrypted frames as private-app packets,
and the firmware carries them over LoRa, relaying through up to 3 other radios.

**Set up each radio once:**
1. Flash Meshtastic (for example with the web flasher at flasher.meshtastic.org) onto a supported board such as a
   LILYGO T-Beam, Heltec V3 or RAK WisBlock.
2. In the Meshtastic app, set the LoRa region for your country, and give every radio the same **private primary
   channel** with its own key. TerraLink's own encryption doesn't depend on it, but a private channel keeps your
   traffic off public meshes.
3. Close the Meshtastic app (a radio talks to one phone at a time).

**Connect it in TerraLink:** Settings → *LoRa radio* → *Find LoRa radios* (on the Mac and Windows: Settings → *Long Range*) and
pick the radio. Pair with the PIN on the radio's screen, or 123456 for boards without one. TerraLink remembers the
radio and reconnects whenever it is in range.

**What to expect:**
- Every TerraLink device heard on the radio's LoRa mesh shows an amber **LoRa** badge; devices behind it show
  *N Hops · LoRa*. Chats over LoRa show *LoRa link: text only, and messages can take a minute.*
- Text and the Emergency Channel work, with delivery marks in direct chats. Group messages cross LoRa too, but members
  confirm them only over Wi-Fi or Bluetooth. Voice doesn't work. Direct messages over LoRa are capped at
  1,000 characters.
- LoRa is slow (about 1 kbit/s on the default preset), and many regions cap airtime, for example at 10 % in Europe.
  TerraLink keeps LoRa traffic small: frames are deflated and split into 200-byte fragments; chat goes first, then
  broadcasts, then housekeeping; hellos go out every 5 minutes and route announces every 3 minutes; and one
  broadcast covers every device on the radio. Handshakes wait up to 60 s, and retries over LoRa wait at least 90 s.
- Peers heard over LoRa stay listed for 15 minutes without news. A peer that Wi-Fi or Bluetooth also reaches uses the
  faster link, and falls back to LoRa when that link goes.
- From 0.5.0, route announces carry a *slow* flag, so devices beyond a LoRa hop know the route is slow. It is sent
  only to peers on 0.5.0 or later.
- Status: tested against a simulated Meshtastic radio. It has not yet been field-tested on real hardware.

## Linking sites with long-range Wi-Fi bridges

A pair of point-to-point Wi-Fi radios can join two sites several kilometres apart, and TerraLink then works across
the link as on one network, voice included.

- **Bridge (transparent) mode:** both sites share one network. Discovery just works; nothing to set up.
- **Routed mode** (each site has its own subnet): multicast discovery doesn't cross the link. Give one always-on
  device at each site a fixed IP, and on each of them pin the other: Settings → *Pinned sites* → *Pin a site* (Mac and
  Windows: Settings → *Long Range*), or tick *Keep reconnecting* in *Connect by address*. TerraLink re-dials a pinned site
  every 15 s (30 s in Eco mode) while it isn't answering, and the rest of each site reaches the other through those two devices.
  Allow TCP and UDP port 45001 across the link.

## Bluetooth Long Range

Android phones whose Bluetooth supports LE Coded PHY also advertise and scan in Long Range mode, which reaches several
times farther than normal Bluetooth, up to about 1 km in the open. Both phones need it, so Macs, PCs and older phones
stay on normal range. Settings → *Bluetooth* → *Long Range* switches it off, and reads *Not supported on this phone*
where it isn't available.

Links to a phone seen over Long Range switch automatically. Every 5 s the link's signal is read: two readings at or
below -85 dBm move it to Long Range (Coded PHY, S8), and three at or above -70 dBm move it back to normal speed
(1M PHY). macOS gives apps no control over this, so the Mac stays on normal Bluetooth.

Calls keep going on Long Range at lower quality: the phone tells the core when its link switches, and voice drops to
10 kbps with two frames per packet, about half the airtime.

## Mesh map

A sonar-style view of who is reachable and how. On Android, switch Nearby from list to map with the toggle beside its
heading. On the Mac, the map fills the right-hand pane whenever no chat is open; *Mesh Map* in the sidebar returns
to it. On Windows, *Mesh Map* sits under Pinned in the sidebar.

- You sit in the middle, with one ring per hop count. Green peers are direct; orange peers are reached through
  relays. Tap or click a peer to open the chat; right-click it on Windows for its info.
- The dotted lines are the routes messages actually take: each peer is joined to the node just before it on its
  path. The map shows each peer's single best route, so a mesh with loops is drawn as a tree.
- From 0.4.5, mesh announces carry that "node before" (`AnnouncedPeer::parent`). It is sent only to peers on 0.4.5
  or later, which can decode it. Older peers get the old frame layout, so mixed versions keep routing. Peers that
  can't report the full path are joined to their next hop instead.
- The sweep stops when the system's reduce-motion setting is on (Android: *Remove animations*; Windows: *Animation effects* off).

## Peer telemetry

Tap a chat header (or click it on the Mac or Windows) to open the peer info screen.

- **What each device advertises, in plaintext** (like the display name). It is sent in UDP beacons, the TCP hello and
  mesh announces, so 2-hop peers get it too:
  - brand, model, OS and app version;
  - battery % and charging state;
  - sound mode (sound, vibrate, silent or Do Not Disturb) and volume %. Android reports the ring volume, which is
    what TerraLink calls ring on. The Mac reports output volume and mute; macOS has no vibrate mode, and apps
    can't read its Focus state. Windows reports the default speaker's volume and mute.
  - beacon interval and network mode (for example "Wi-Fi Direct · host"; the group password is never sent);
  - how many direct neighbours and reachable peers it has.

  A status change is pushed to peers at once only when:
  - charging starts or stops, or the battery drops below 15 %;
  - the sound mode changes, or the volume goes to or from 0;
  - the network mode changes.

  Otherwise the change rides on the next beacon. Builds before 0.3.0 ignore these fields. Update all devices together, because older builds may
  reject the longer frames.
- **Computed locally, never sent:**
  - **Signal bars (0–3)** and *Route quality*: the weakest of the first hop (Wi-Fi strong, Bluetooth by signal
    strength, LoRa weak), the hop count, a LoRa crossing and the round-trip time.
  - **Distance:** from Bluetooth RSSI, using the log-distance model in `core-rust/src/telemetry.rs`
    (`TX_POWER_1M_DBM = -59`, `PATH_LOSS_EXPONENT = 2.7`, EMA α 0.3). Distance is shown only for direct peers;
    relayed peers show "N hops". Expect ±50 % or worse through walls and pockets. To calibrate, hold two devices
    1 m apart and set `TX_POWER_1M_DBM` to the RSSI shown in the info screen. Readings older than 30 s count as
    unknown.
  - **Latency:** from delivery receipts, handshake round trips and pings.
  - **Chat statistics.**
- **Ping:** the *Ping* button sends an encrypted ping and shows the round trip, the hops each way, and how the answer
  came in, for example *42 ms · 2 hops there, 2 back · Wi-Fi via Aisyah's phone*. It needs 0.8.0 or later on both
  devices.
- **Profile icon:** pick one of 16 icons and 10 colours in Settings. It shows next to your name on other devices on
  0.8.0 or later. Like the name, it is self-chosen and not verified.
- **Safety number:** 30 digits derived from both devices' Ed25519 identity keys (BLAKE2s, sorted, so both sides show
  the same number). Compare it in person, then switch on *Mark as verified*. A PeerID is a hash of its key, so a
  verified PeerID can never silently change keys.
  - Keys are stored in SQLite (`peer_keys`) after the first Noise handshake or signed broadcast. The number is
    therefore available offline.

## Known devices, blocking and spam limits

- **Known devices.** Every peer you have seen is remembered in SQLite (`known_peers`): name, last address,
  first and last seen, and how many times it reappeared. Peers that are not nearby are listed under *Known
  devices* (Android) or in the *Known Devices* sidebar section (Mac, Windows), so you can open their chat history.
  Messages to them stay queued until a route appears.
- **Trust and block.** Long-press a peer (Android) or right-click it (Mac, Windows), or use the peer info screen.
  - **Block is personal.** A blocked peer is hidden, and nothing they send reaches you: direct messages,
    emergency broadcasts and calls are all dropped. Your device still relays their traffic for other people,
    so one user's block list can't cut a path through the mesh. Blocking clears trust, and unblocking
    delivers anything still queued.
  - **Trusted** peers skip the rate limits below and can always reach you.
- **Trusted Peers Only** (Settings on every app; also the shield button in the Mac toolbar and the Windows sidebar). Direct messages from
  peers you haven't trusted are still stored, but arrive silently as *message requests*: no notification or
  unread count, just a *Request* badge and a banner in the chat with *Trust* and *Block*. Their calls are
  declined automatically. Emergency broadcasts still reach you unless the sender is blocked.
- **Rate limits** are token buckets in `core-rust/src/antispam.rs`. They are bounded to 256 entries each and
  run no timers.

  | Limit | Allowed |
  |---|---|
  | Direct messages per sender | burst of 10, then 1 every 2 s (a voice message counts once, when complete). A sender who empties the bucket is muted for 60 s, and dropped messages get no delivery receipt, so the sender's app retries later. |
  | Call invites per sender | 1 every 15 s. A redial right after a decline is declined automatically; an answered call resets this. |
  | Ring and SOS per sender | 1 new alert of each kind every 15 s, and only from trusted peers |
  | Emergency broadcasts per sender | burst of 10, then 1 every 5 s (signature checked first) |
  | Group messages per sender | burst of 20, then 1/s |
  | Relayed voice per sender | burst of 120, then 60 packets/s |
  | Mailbox deposits per sender | burst of 40, then 1 every 2 s |
  | Pings answered per sender | burst of 10, then 1/s |
  | Handshakes per sender | burst of 6, then 1 every 10 s |
  | Relayed envelopes per sender | burst of 60, then 10/s |
  | Frames per direct link | burst of 300, then 60/s |

  Trusted peers are exempt from the per-sender limits, except for Ring and SOS. The relay and link limits apply to everyone, to stop one
  device from flooding the mesh.
  A sender's ID on the wire is not authenticated until the encrypted session, so the per-sender limits are keyed
  by the link it arrived on as well as the claimed sender.

## In a crowd (from 1.2.0)

Emergency broadcasts and group messages go to every device, so in a room full of people most copies would be repeats.
From 1.2.0 devices share that work out. Nothing on screen changes.

- **Fewer copies.** A device doesn't pass a message on to a neighbour that already got it from the same sender. Both of
  them must have said recently that they are connected to each other. Two other devices still send that neighbour a
  second and third copy, in case a link has just failed. When anything is unclear, the message goes to everyone, as before.
- **Detours don't cut a message short.** If the first copy made a detour and a later one can still travel further, the device
  passes that one on too, without showing the message again. It skips neighbours that got the better copy already.
- **Smaller routing updates.** Devices on 1.2.0 tell each other only what changed, and ask for the whole list when they
  missed something. The whole list still goes out every 12th beat. Older devices get it every time.
- **LoRa.** When several devices on one Wi-Fi have radios on the same LoRa mesh, one of them sends a broadcast over it.
  The others wait 5 seconds each in turn, and send only if they didn't hear it on their radio.
- A message never goes further than 5 hops from here, whatever its sender claims.

| 20 devices, all connected (simulated on one computer) | 1.1.0 | 1.2.0 |
|---|---|---|
| Copies of one broadcast | 361 | about 57 |
| Routing updates per beat, whole room, once settled | about 545 KB | about 97 KB |

The full saving needs most devices on 1.2.0. With more than 64 devices in one place some can't be listed in an update, so
more copies are sent. The numbers come from `core-rust/tests/crowd.rs`; real radio interference hasn't been measured.

## Carried messages (from 1.2.0)

Emergency broadcasts and group messages also reach people who were out of range when they were sent. Every device keeps the
ones it sent or heard. When two devices meet over Wi-Fi or Bluetooth, they compare lists and fetch what they miss, emergencies
first. Someone who walks from one place to another carries the messages along.

- **What arrives late** shows the time it was sent. A notification for a late emergency reads, for example, *Emergency at
  14:05*. Each message shows once, and one you deleted doesn't come back.
- **Checks:** a broadcast is taken only if its sender really signed it, and only if it is at most 6 hours old, plus an hour
  for clocks that differ. Group messages stay sealed; a device outside the group can't read what it carries.
- **Key changes:** a member who is away while the group's key changes can read the newer messages only after the creator's
  device has given them the new key. Until then the messages wait. If the key changes twice meanwhile, messages sent
  between the two changes stay unreadable to them.
- **Holding for others** (*Hold messages for others* in Settings): when off, a device still carries emergency broadcasts and
  its own groups' messages, but nothing from other groups.

| Limit | Value |
|---|---|
| Emergency broadcasts | 6 hours, 20 per sender; at most 40 from one sender are shown, unless you trust them |
| Group messages | 24 hours, 200 per sender; up to 8 KB each for groups the device isn't in, so no voice messages |
| Everything carried | 500 messages, 5 MB; the oldest group messages are dropped first, emergencies last |

Both devices need 1.2.0 or later. Nothing is carried over LoRa, which is too slow for it.

## Measured (Dec 2026, this repo)

| Target (PRD) | Measured |
|---|---|
| APK < 8 MB | **4.70 MB** arm64-v8a, **4.06 MB** armeabi-v7a (0.5.4 release, R8) |
| DMG < 8 MB | **3.2 MB** (0.5.4, universal arm64 + x86_64) |
| Windows exe | **6.1 MB** portable x64 exe, 3 MB zipped (CI build after 0.5.4) |
| Voice | LAN phone ↔ Mac: 0–0.2 % loss, ~7–20 kbps, 20–80 ms jitter buffer |
| Android RAM idle < 25 MB | **~58 MB PSS** (release; Java heap 6 MB, native 23 MB, incl. ART + Compose/HWUI) |
| Android RAM in call < 45 MB | **~61 MB PSS** |
| Android CPU idle < 0.5 % | ~1.3 % of one core with the UI on screen (≈0.17 % of the 8-core device) |
| macOS RAM | ~90 MB footprint (Debug, SwiftUI). The Rust core thread is parked in `kevent` when idle |

The memory targets are not met. Most of the footprint is the platform UI runtime (ART + Compose, AppKit +
SwiftUI), not the Rust core. The PRD's fallback (XML Views on Android) is the next lever if the targets are firm.

## Differences from the PRD

- **mDNS/DNS-SD deferred.** The custom multicast beacon, subnet broadcast and BLE exchange cover discovery.
- **TCP instead of QUIC** for the reliable channel (the PRD allows either; TCP is lighter).
- **Bluetooth uses BLE L2CAP, not Classic RFCOMM.** Classic needs MAC addresses that neither Android 6+ nor macOS
  expose, and usually pairing. L2CAP channels connect straight from a BLE scan. Bluetooth calls ride the same links
  instead of a separate RFCOMM voice channel, and keep TerraLink's encryption rather than the PRD's plaintext JSON
  control messages and `0xAA55` framing. The PRD's heartbeat watchdog becomes the 10 s lost-link timer.
- **LoRa runs on existing Meshtastic radios** rather than custom firmware: off-the-shelf boards, no flashing of our
  own code, and the radios' own relaying.
- Android uses a Wi-Fi Direct **group** (legacy-client compatible) instead of `LocalOnlyHotspot`, so Macs can join.
