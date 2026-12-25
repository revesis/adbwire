# Android feasibility gate

Use a debug build running as an ordinary app on an owned test phone. Keep existing wireless debugging and network settings intact. Do not treat shell access as app access.

1. Run discovery for each native service type separately. Record discovery, resolution and local-address match independently. Reject other devices, ambiguous candidates and stale interfaces.
2. Compare against the port visible in Android settings. A match is not authentication. If discovery fails, test the user-supplied local port separately.
3. Verify local reachability without scanning. Distinguish a socket opening from a successful stock ADB session.
4. With explicit user approval, open the native pairing screen and verify temporary local forwarding using a separate test host identity. Never record codes. Confirm that the route closes on cancellation.
5. Verify that closing and reopening Flutter neither duplicates the service nor loses visible Stop controls.
6. Defer network changes, reboots, cellular testing and legacy TCP exposure tests until separately approved.

Record API level, ABI, service type, method, outcome and sanitized failure category only. Do not collect addresses, identifiers, payloads or pairing secrets.

## App navigation (API 30)

Verified Home, Devices, Settings and Diagnostics on a physical phone. Dark mode survived exiting and reopening the activity; System mode was restored after the check. A manual debugging check populated Home with a local match for the current ADB port. These observations do not establish device pairing or internet connectivity to a relay.

## Physical loopback stack test (API 30, ARM64, debug build)

On a physical Android 11 test phone, the debug APK was installed and development certificates/config were placed in app-private storage. The host ran the loopback relay and bridge CLI with explicit development certificates and used an existing authorized wireless-ADB connection plus `adb reverse` only as a local test transport underlay between phone loopback and host loopback. Wi-Fi/VPN/wireless-debugging settings were not changed.

After tapping Settings → Device agent → Start, `DeviceAgentService` ran as a foreground service, the device control channel registered, and host stock `adb connect 127.0.0.1:15666` showed the device as `device`. Stock `adb -s 127.0.0.1:15666 shell` returned `transport-ok` and SDK `30`. Revoking the bridge member through the admin socket made that transport report `device offline`. The test config, reverse mapping, service and host daemons were then stopped/removed; the direct wireless-ADB transport remained connected.

This proves the Android app/JNI/service, NSD local adbd connector, local development certificates, relay/bridge/device forwarding and stock ADB round trip on this one device with local test transport. It does not verify public-network VPS relay, cellular-only operation, other vendors/versions, production enrollment or long-duration service survival.

## Simulated VPS relay test (LAN, API 30)

The static x86_64 Linux binary was deployed temporarily to `192.0.2.10` and started with `--relay-bind 0.0.0.0:17443 --relay-allow-public` and development certificates. The host bridge connected to `192.0.2.10:17443`; the Android device-agent config used the same relay address (no `adb reverse`). The VPS listener showed separate established connections from the Android device (`192.0.2.21`) and the Linux bridge host (`192.0.2.22`).

Stock `adb connect 127.0.0.1:15666` then reported the phone as `device`, and `adb -s 127.0.0.1:15666 shell` returned `vps-transport-ok` and SDK `30`. Revoking the bridge member through the VPS admin socket made the transport report `device offline`. The temporary VPS directory/process, host bridge, phone test config, and revoked transport were removed afterward; direct wireless ADB remained `device`. This simulates a VPS on the LAN, not Internet DNS/firewall traversal, NAT, IPv6, QUIC or cellular-only operation.

## Public VPS relay test (API 30, ARM64)

The ARM64 static Linux binary was deployed to a cloud VPS at public address `203.0.113.10`. The relay was bound to loopback `127.0.0.1:17443`; nginx stream SNI passthrough exposed it on TCP 443 for `relay.example.org` while existing HTTPS sites were routed to their original backend. The Android device-agent configuration used `203.0.113.10:443` with server name `relay.example.org`; the Linux bridge connected to the same endpoint and registered its host SPKI as a bridge member. Enrollment used the public enrollment listener on TCP 17444. All certificates were development PKI material.

The relay configuration was later moved to a lower-latency x86_64 VPS at `203.0.113.20`. The static Linux binary runs from `/srv/adbwire-relay`, bound to `127.0.0.1:17443`, with nginx stream SNI passthrough on TCP 443 for `relay.example.org` and firewalld allowing `443/tcp`. The new relay reuses the same development relay certificate/key, CA and bridge/device membership. On the same phone and bridge, 30 `adb shell true` round trips through the device agent measured a median of `231.1 ms` (mean `254.7 ms`, P95 `329.6 ms`) versus `942.4 ms` median on the old VPS; TCP connect to port 443 measured `62.5 ms` versus `289.0 ms`. The phone `device-agent.json` and host bridge configuration were switched to `203.0.113.20:443`, and an end-to-end approval/shell round trip through `127.0.0.1:15667` returned `switched-vps-ok` / SDK `30`.

The first phone Wi-Fi network injected `RST Connection prohibit!` after TLS handshake even on port 443 with the real domain name; a second Wi-Fi network allowed the traffic. On the allowed Wi-Fi the device control connection stayed registered and NSD resolved the local `_adb-tls-connect._tcp.` advertisement (port 40019). After tapping the notification Approve action, stock `adb connect 127.0.0.1:15667` reported the phone as `device`, and `adb -s 127.0.0.1:15667 shell` returned `vps-ok` with the expected device model. No `adb reverse` or `local-adbd-port` file was used. This validates public relay traversal on one device/network with development PKI; it does not validate production PKI, cellular-only operation, other vendors/versions or long-duration service survival.

A second physical device (Android 17) enrolled through a scanned enrollment QR, showed the in-app approval overlay and completed a public-relay stock `adb` shell round trip (`device2-public-ok`, SDK 37). Native Android ADB key authorization remained separate: only the host key authorized for the second phone was able to complete ADB TLS through the bridge.

### Local debugging connector crash fix

While approving on the new Wi-Fi, the app crashed because `LocalDebuggingConnector$Probe.finish(null)` called `LinkedBlockingQueue.offer(null)` after the four-second NSD timeout. The queue was changed to transport a non-null wrapper, and `DebugEndpoint.isLocal()` plus NSD callbacks now catch interface/callback exceptions. Logcat confirmed the process no longer exits on timeout; the device agent reported `forward:Timeout` for stale routes and later completed the full public-relay session.

After rebooting the same phone, the device-agent control connection re-registered over the public relay, but the first Wireless debugging enablement did not advertise `_adb-tls-connect._tcp.`; the app's NSD lookup returned `forward:Local` instead of crashing. Toggling Wireless debugging off and on restored the NsdService advertisement (new port 38481). With no `local-adbd-port` file present, the next approval resolved NSD and completed the public-relay path (`pure-nsd-after-toggle-ok`, SDK 30). The ad-hoc `local-adbd-port` test file was deleted; this OEM Android 11 quirk currently requires the user to toggle Wireless debugging off and on after reboot, and surfacing that guidance in the app remains pending.

### Wireless debugging guidance

The app now surfaces the OEM/Wi-Fi toggle problem without changing system settings itself. On start, resume, a default-network change and after debugging discovery, it reads `Settings.Global.ADB_WIFI_ENABLED` through the Pigeon host API (`wirelessDebuggingState`) and shows a guidance card on Home, Diagnostics and Settings only when the saved local TCP endpoint is not working and either the setting is disabled or debugging discovery returns zero announcements. A responding saved `local-adbd-port` (`localTcp: true`) keeps the guidance hidden so USB-initialized TCP debugging does not prompt for Wireless debugging. The card explains that Android may turn wireless debugging off after a Wi-Fi change and that the device agent may need a restart.

`Open Wireless debugging` first attempts `android.settings.WIRELESS_DEBUGGING` and falls back to the public `Settings.ACTION_APPLICATION_DEVELOPMENT_SETTINGS` page; on the API 30 OEM device only the Developer options activity resolves, so the user still performs the actual toggle. Returning to adbwire rechecks the setting and reports whether it is on or off; the prompt clears after a successful discovery or when the setting becomes enabled. The guidance never writes global settings, grants privileged permissions or starts adbd. Flutter widget tests cover disabled-state prompting, launch failure feedback, zero-announcement prompting, suppression while local TCP works, clearing after successful discovery and return from settings. Physical verification completed on the API 30 device as recorded below.

The same card also shows the local ADB daemon status. `adbdStatus()` checks a saved `local-adbd-port` by making a short loopback TCP connect (returning `running` or `stopped` with the port and `localTcp: true`) and otherwise reports `stopped` when wireless debugging is disabled or `unknown` until a debugging discovery verifies the `_adb-tls-connect._tcp.` advertisement. Debugging discovery updates the status to `running` with the discovered local port or `stopped` when no service is seen; refreshing from Home prompts a discovery check when wireless mode is unverified. The UI displays `ADB daemon · Running/Not running/Not verified` without reading `/proc`, running shell commands or using privileged permissions. Widget tests cover the displayed status, resume refresh, local-TCP failure text and discovery-driven updates.

Physical verification on a physical Android 11 test phone (API 30, ARM64, debug APK SHA-256 `f3a3a07ef4998a294b4e8e85d7eb16d67a50024f518d7d35b2a10f6d5433fd5c`): with wireless debugging off, USB debugging on and `adb tcpip 5555` active (`service.adb.tcp.port=5555`), Home, Settings and Diagnostics showed no Wireless debugging prompt, and Home displayed `ADB daemon · Running · port 5555` with `Saved local TCP endpoint responds.` A debugging discovery returned one unresolved advertisement, not zero announcements. Running `adb -s 192.0.2.21:5555 usb` restored USB mode (`service.adb.tcp.port=0`) while wireless debugging stayed off; the `Wireless debugging is off` prompt appeared in Diagnostics and Settings. Re-enabling `adb tcpip 5555` cleared the prompt on resume and restored the Home daemon status. The saved `local-adbd-port` file (`5555`) was preserved across reinstall. Zero-announcement suppression with local TCP working remains widget-tested only because this run observed one unresolved advertisement.

The phone was then moved to a different Wi-Fi network (`192.0.2.0/24`, not reachable from the Linux bridge host) and the debug APK was rebuilt so the packaged JNI library matched the current Rust sources. After starting the device agent, the control connection registered at the public relay, NSD automatically resolved the new local port (`40265`) during approval, and stock `adb -s 127.0.0.1:15667 shell` returned `new-wifi-public-ok` and SDK `30`. No `local-adbd-port` file or `adb reverse` was used; USB ADB was used only for test diagnostics and was not part of the forwarding path. After unplugging USB, restarting Wireless debugging and restarting the device agent, a fresh approval completed with stock `adb -s 127.0.0.1:15667 shell` returning `wireless-only-ok` and SDK `30`.

## Device agent service and UI entry

`DeviceAgentService` is a non-exported `connectedDevice` foreground service with a visible notification and Stop action. It starts `DeviceAgent` only when the private app file `device-agent.json` exists and notification permission is enabled. On Android 13+, starting the device agent requests the runtime notification permission; Settings distinguishes missing enrollment configuration, denied runtime notification permission and disabled app notifications in its error message. Service startup is asynchronous: Settings retries the running-state refresh after Start, and repeated Start requests while the native agent is already running are treated idempotently instead of stopping the active agent. `LocalDebuggingConnector` uses the explicit port in app-private `local-adbd-port` for USB-initialized TCP debugging only when that file exists, and otherwise performs a fresh `_adb-tls-connect._tcp.` discovery for every stream, revalidates the resolved address as local, connects with no proxy and transfers the connected socket fd to Rust. Note that `adb tcpip 5555` makes adbd reachable beyond loopback on the device's network interfaces; the relay does not protect that direct listener.

On a physical API 30 device, `adb tcpip 5555` was used and the host direct ADB transport was then disconnected. With the Android app's VPS relay configuration and the loopback connector, stock `adb -s 127.0.0.1:15666 shell` returned `tcpip-vps-adbwire-ok / SDK 30`. The VPS listener showed the Android control/data connections and the Linux bridge connection; no `adb reverse` was used and no direct host-to-phone ADB transport remained. This confirms the adbwire path works without Android wireless debugging on this device, while the direct plain-TCP adbd port 5555 remains network-exposed until disabled/rebooted or changed.

On a physical Android 17 (API 37) test phone connected through the public relay, host `adbwire tcpip --data-dir DIR --port 5555 --json phone2` completed the assisted switch from a reconnected wireless session (`service.adb.tcp.port=0`, no `local-adbd-port` file): it wrote and verified the app-private `local-adbd-port`, invoked stock `adb tcpip 5555`, reconnected the loopback bridge endpoint and verified `service.adb.tcp.port=5555`. Afterward stock `adb -s 127.0.0.1:15668 shell` returned `tcpip-command-ok`, the expected device model, the saved local port `5555` and the device's local Wi-Fi address. An earlier offline attempt failed closed with `tcpip_device` before running `adb tcpip`. This is host CLI and shell evidence; no separate unprivileged-app measurement was collected.

### Screen-off resilience and automatic reconnect

`DeviceRuntime` previously ran a single control connection and exited on the first network error, leaving the service foreground notification shown while the agent stayed offline until the user tapped Stop and Start. It now relinks the control channel with capped exponential backoff and jitter (1 second initial delay, 30 second cap, delay randomized between half and the full capped value). A successful registration resets the backoff. Shutdown cancels a pending retry immediately. Recognized authentication, identity, protocol and authorization failures are non-recoverable and stop the runtime instead of reconnecting; a relay rejecting a revoked member simply closes the channel, so reconnection remains fail-closed.

While the user-started `DeviceAgentService` runs, it holds a non-reference-counted `PARTIAL_WAKE_LOCK` and a `WIFI_MODE_FULL_LOW_LATENCY` Wi-Fi lock so screen sleep does not suspend the CPU or Wi-Fi radio. Both locks, the foreground notification and the runtime are released on explicit Stop or service destruction. The service returns `START_STICKY` after a valid start so Android can recreate it after an unexpected process kill; an explicit Stop action uses `START_NOT_STICKY` and cancels reconnection. The approval poller stops the service if the native runtime exits with a non-recoverable error. This adds the normal `WAKE_LOCK` and `CHANGE_WIFI_STATE` manifest permissions and does not change wireless debugging, network selection or any system setting.

**Host evidence:** `cargo test --locked -p adbwire-device` covers a dropped initial connection and repeated control disconnects; the runtime registers again with a short test retry policy, signals readiness once, and exits promptly on shutdown. The retry delay unit test bounds every delay between half and the full capped exponential value.

**Device evidence (physical test phone, Android 17 / API 37, debug build versionCode 4):** The debug APK was installed over the previous build and the Device agent was restarted. `dumpsys activity services` showed `DeviceAgentService` running in the foreground with `startCommandResult=1`; `dumpsys power` showed the `adbwire:device-agent` partial wake lock held by the app process; and `dumpsys wifi` showed `WifiLock{adbwire:device-agent type=4 ...}` attributed to the app. The app PID stayed stable and stock `adb -s 127.0.0.1:15668 shell` remained responsive over the public relay. A screen-off attempt reached `mWakefulness=Dozing`, but the screen woke and keyguard went away about two seconds later, so this run did not sustain a controlled screen-off interval and does not prove long-duration Doze survival.

### Device agent connection status

The native device runtime reports explicit control-channel states: `Connecting` before the first relay registration, `Connected` while the authenticated control channel is registered, `Reconnecting` while a dropped channel is retried with backoff, `Stopped` after an explicit stop or clean shutdown, and `Failed` after a non-recoverable runtime error. `NativeCore.deviceAgentState` exposes this state through Kotlin to Pigeon as `DeviceAgentStatus.phase`.

Settings polls `deviceAgentState()` once per second while visible and displays `Stopped`, `Connecting…`, `Connected`, `Offline · reconnecting…` or `Failed · stopped`; Start/Stop follow the active states. The foreground notification uses the same phase text (`Connecting to relay…`, `Connected to relay · device agent active` or `Reconnecting to relay…`) instead of always claiming an active session, and the service stops itself when the runtime exits. Host tests verify the runtime status sequence `Connecting → Connected → Reconnecting → Stopped` across initial failure, repeated control disconnects and shutdown; Flutter widget tests cover state labels and one-second refresh.

### Control-channel heartbeat

After control registration, `DeviceRuntime` writes one `CONTROL_HEARTBEAT` byte every 30 seconds on the same authenticated control channel. The relay accepts the byte as a keepalive, rejects any other unexpected device-to-relay control byte, and closes the control channel when 90 seconds pass without a heartbeat, including connections that never send one after registration. Older agents without heartbeat support are not accepted. The heartbeat is not forwarded to ADB and cannot create routes or authorize hosts.

The heartbeat keeps NAT mappings and the nginx stream proxy from expiring idle control connections and lets the device detect a broken write path and enter `Reconnecting`. Deployment proxy timeouts remain a long safety fallback rather than the primary liveness mechanism. Host tests cover heartbeats keeping a control channel open, the relay closing it after heartbeats stop, and closure when no heartbeat is ever sent; the end-to-end device runtime test verifies forwarding continues with a short heartbeat interval without re-registering.

`DeviceAgentService` polls for pending host approval and posts a high-importance notification prompting the user to open adbwire; the notification has no Approve or Deny actions. While the Activity is started, it polls the pending approval and pushes changes to Flutter. The app displays a modal approval overlay with the complete bridge SPKI hex, an explicit warning that ADB access is not read-only, and in-app Approve and Deny controls. Pending requests time out after 30 seconds and fail closed.

On a physical API 30 device, a new adbwire connection produced the informational notification (no Approve action present in the notification) and the in-app overlay with the full 88-character bridge SPKI. Tapping Approve inside the app completed stock `adb` shell (`inapp-t2-ok`). The in-app Deny path and expiry behavior are covered by widget and Rust authorizer tests; physical Deny and timeout taps were not separately automated.

### Paired host trust and policy

The device agent configuration pins one bridge SPKI (`bridge_pin`). The Devices screen reads that pinned host and its private trust record through JNI, displaying the SPKI SHA-256 fingerprint, the complete bridge SPKI hex, the current policy and the last approved session time. The configured pin is always the only bridge identity eligible for a prompt: any other relay-forwarded pin is denied without prompting, and the end-to-end TLS handshake independently pins the same bridge SPKI.

Session policy defaults to **Ask every time**, which keeps the existing 30-second explicit in-app approval overlay for every stream. **Allow while running** auto-approves streams from that host only while the current user-started `DeviceRuntime` is active; the allowance is process-local, requires a running agent to enable, and is cleared on runtime start, stop, failure or service destruction. **Block host** denies all requests from the pinned host without prompting, cancels any pending approval for it and persists the block; switching back to Ask re-enables explicit prompts. Approval updates `last_approved_at` only after the record is rechecked against a still-unblocked store.

Records live in app-private `device-hosts.json` beside the agent configuration, written atomically with mode 0600. A missing file means default ask; a corrupt, oversized, symlinked or non-0600 file fails closed: the authorizer denies requests and Devices shows an explicit unavailable state instead of an empty list. Host approval remains separate from native Android ADB authorization; pairing or policy never replaces Android's own debugging confirmation.

**Host evidence:** `cargo test --locked -p adbwire-android` covers default host listing and SPKI fingerprinting, wrong-pin denial, approval persistence with mode 0600, blocking, corruption and unsafe-permission failure. Flutter widget tests cover the paired-host card, full fingerprint/key dialog, policy changes, the running-agent prerequisite for Allow while running, unavailable/retry states and empty enrollment guidance.

The Settings screen has a **Scan enrollment QR** action backed by the camera/ML Kit scanner plugin. It accepts `adbwire://enroll?d=<base64url(gzip(minified bootstrap))>` or `adbwire-enroll:v1:<payload>`, bounds the compressed and decompressed sizes, writes the bootstrap JSON to app-private `device-enroll.json` mode 0600, generates keys/CSRs in app storage, redeems the invite over the server-authenticated enrollment TLS listener and writes the final agent configuration; a matching `adbwire://enroll` deep link can also open the app from an external scanner. The older Enrollment file picker/Enroll action remain as fallbacks.

`adbwire device-enroll` now generates the complete development device bundle (keys, certificates, CA and `device-agent.json`) through the private admin socket so manual certificate/SQLite assembly is no longer needed; the output still has to be copied into the app private directory in this development build.

The Settings screen now exposes Device agent status and Start/Stop. Without a valid development configuration the start reports that configuration is unavailable. Enrollment through QR or file, in-app host approval and the paired-host policy UI are implemented; device evidence for the device agent service and approval path is recorded below.

## Device agent JNI adapter

`NativeCore.startDeviceAgent` / `stopDeviceAgent` / `deviceAgentRunning` and the Kotlin `DeviceAgent` wrapper manage a process-local `DeviceRuntime`. The development config JSON names the relay address, device id, role-specific key directories, membership/inner DER certificates, trust root, server names and expected SPKI pins; it is an explicit local development input, not enrollment or production provisioning. No Flutter UI or foreground service starts the agent yet.

Each stream asks the Kotlin `LocalAdbConnector.openLocalAdb()` callback for a freshly validated, connected local socket fd; Rust treats a negative fd as unavailable and closes that stream. No arbitrary host/port API is exposed to the app. The Android adapter maps Rust `Io`/transport failures to closing the stream and exposes only boolean lifecycle results. Host unit tests cover config validation; the ARM64 JNI build verifies symbols. Physical-device agent operation remains unverified.

## Offline approval rehearsal

Open **Devices → Practice session approval**. This is a simulation with one synthetic host (32 bytes of 0xa5), not a fingerprint received from a peer. It cannot initiate discovery, a socket, a timer service, host pairing or ADB. No real trust records are loaded or changed.

Flutter sends typed local actions and the last observed revision over Pigeon. Kotlin supplies Android elapsed realtime, including suspend. The Rust JNI adapter holds a separate process-local exclusive gate, not an application session. It retains pending handles internally and discards approved handles. The UI shows remaining seconds from native snapshots, not a locally decremented authorization clock.

- Requests expire after 20 seconds. Approval starts a 60-second simulated debugging session. Expiry is evaluated on snapshot or action, including before a late decision.
- Deny or disconnect ends the current exercise. Revoke removes the synthetic host until explicit demo reset or process death. Reset does not issue a new grant.
- Navigation away or Activity pause cancels pending and active exercises. No grace or reconnection applies. Previous revisions cannot approve a replacement request.
- Host Rust tests exercise state transitions. Flutter widget tests use fake platform responses. A Linux JVM check loaded the host JNI library; the ARM64 debug APK contains the native entry point. These checks are distinct from the physical regression below.

### Physical rehearsal regression (API 30, ARM64)

The installed debug build displayed the entire 64-character synthetic fingerprint on two lines. Denial returned to a requestable state. Approval displayed a simulated session; disconnect ended it. Revoking during a separate active session removed the request action until explicit reset.

With no clock manipulation, the 20-second prompt expired and removed the decision buttons. A separate 60-second grant displayed 57 seconds, then 28 seconds, then "Time limit reached". These are sampled UI observations, not precision measurements of the expiry boundary. Sending an active demo to the background and hot-resuming showed "Practice session cancelled". Leaving a pending request with Back and reopening the rehearsal also showed cancellation.

After the exercise, passive debugging discovery found one local match and Home reflected the port. TCP remained "Not tested" in this run. The existing wireless ADB transport stayed available. This verifies the Flutter/Pigeon/Kotlin/JNI/Rust demo on one device, not real peer trust, pairing, network authorization or stream termination.

## Discovery safeguards (host-tested)

The five-second native NSD window is independent of the seven-second Flutter response budget. Each network snapshot has a two-second UI budget. A Flutter timeout stops waiting; it does not cancel platform work. Native cleanup runs when the activity pauses or the NSD window closes. A retry never starts automatically. A denied discovery request is not a successful check with zero announcements.

A null network event means observation is unavailable, not an offline link. Discard cached ports and in-flight results on a loss of observation even if the same generation returns. Recheck after discovery. Reject ports outside 1 through 65535, ambiguous reports and unresolved announcements. Widget tests simulate timing, lifecycle, permission and network failures. The physical regression below covers pause and resume, not permission denial, timeouts or a physical network switch.

Neither discovery button opens a TCP connection. A displayed port is never an authorization token or a reusable connection target.

## One-shot TCP diagnostic (API 30, ARM64)

**Device evidence:** The ordinary debug app on one physical Android 11 device found one debugging advertisement. Its local port independently matched the active Linux wireless ADB transport. With an IPv4 VPN reported as the default network, the separately confirmed check displayed **Connected and closed** for that same port. The button disappeared after the attempt. The existing host transport remained online and responded to a shell command afterward. The host shell was used to observe the app and check the original transport; the app process performed the TCP connect.

**Procedure and limits:** Check the current debugging port independently. Only a single local debugging match can offer the separate confirmation. The platform retains the candidate in memory for use within 60 seconds, not as an arbitrary host/port argument. After confirmation it repeats passive discovery and compares service name, address, IPv6 scope, port and network generation. It checks the local interface again and binds to that local address before connecting. Pause invalidates the candidate and closes an outstanding socket. The check uses no proxy, has a 1.5-second connect timeout and makes no automatic retries. It performs no application reads or writes, TLS negotiation, ADB commands or pairing. Discovery of the pairing service never enables this action.

**Interpretation:** This demonstrates TCP reachability only, not the listener's authenticated identity or permission to use ADB. NSD is not trusted identity evidence. No network switch, native pairing, other Android version, cellular operation or cross-network forwarding was tested. Flutter timeout and cancellation cases are host simulations, not physical fault injection.

## Passive discovery regression (API 30, ARM64)

After an in-place debug update, two separate five-second checks in the ordinary app each found one debugging announcement. The matched port agreed with the working Linux ADB transport and differed from the previous test session. The app did not obtain the port from ADB. Home reflected the new match. TCP reachability remained explicitly untested.

Sending the app to the background after a completed check invalidated the result. A separate check was interrupted by backgrounding before the discovery window elapsed. Returning after the window did not reveal a late port. A manual retry worked. These were hot resumes, not process recreation. No pairing flow, network switching or new app-initiated TCP connection was involved.

The first run showed a misleading network-change message on resume: stopping observation advances the generation even without a physical switch. A widget regression covers retaining the pause explanation when observation restarts. After installing the fix, a fresh local match followed by a hot resume showed "App paused. Check again." without the stale port.

## Default network diagnostics

The activity registers an Android default-network callback only while visible. It sends Dart a link category, non-link-local IPv4/IPv6 presence, validation and metering flags, and a local generation number. No SSID, address, interface name, or Android network identifier crosses this interface. A VPN takes precedence over its underlying transport. Android validation is not a probe of relay availability.

On network replacement, address changes, or an activity stop, invalidate the previous generation. Recheck the generation after NSD finishes. A stale discovery result must not restore an old port. Offline and Wi-Fi-to-cellular transitions are covered by simulated snapshots, not physical network switching.

On API 30, the app reported a validated, unmetered VPN default network with IPv4 configured. NSD still resolved a local match for the existing ADB port. The default network is not necessarily the interface hosting wireless debugging. Changes to an underlying interface may not trigger a default-network callback; revalidate local endpoints before any future use.

## Short foreground service test

On a dedicated test device, tap Start timer test and note the Rust tick counter. Leave the activity, wait a few seconds and reopen it. Verify that the counter advanced without resetting. Stop the test and confirm that both the notification and service disappear. Repeat with notification Stop and the 90-second timeout. Denied notifications must prevent startup.

This is a user-started local diagnostic using the shortService type. It does not validate long-running background operation, network continuity, device sleep or process restoration. No wake lock, boot receiver, automatic restart or network transport is involved.

### Lifecycle reporting

Android owns the process-local state transitions. All Pigeon commands and service callbacks update this state on the Android main thread. Rust owns the tick counter. Flutter reads a snapshot on resume, polls only during transitions and active tests, and ignores outdated replies. A bridge failure offers a status retry instead of repeating a service command.

The normal sequence is stopped → starting → running → stopping → stopped. A rejected start, missing notification access or native startup failure has its own failure reason. A new start clears the old reason. Retained status is not proof of process survival after an OS kill.

On API 30 the same service stayed active across activity recreation (3 to 14 ticks). Manual stop displayed "Stopped in app". In a separate run the activity exited before timeout. Android reported no active service after the deadline, and reopening the activity in the surviving process displayed "Time limit reached" without restarting the service. Notification-stop rendering was tested with a fake Pigeon API only.

### Notification gate (API 30)

With app-wide notifications disabled, tapping Start timer test displayed the notification access warning. Android reported no service for the app. After the owner enabled notifications, Android reported a foreground TimerService and an active notification. After exiting the Flutter screen, no MainActivity record remained, but the same service instance was still in the foreground. Reopening the app showed 25 Rust ticks versus 5 before exit. In-app Stop cleared the service and its notification. A fresh run started at a low tick count and stopped automatically after approximately 90 seconds with the phone awake.

Android registered the notification Stop action. Its accessibility in the OEM notification shade and end-to-end activation were not verified. A registered notification is not proof of a visible, usable stop control. Recheck before enabling longer sessions.

## App updates from GitHub Releases

Settings > **App updates** performs an explicit GitHub Releases check for `revesis/adbwire`. The Dart update service accepts only non-draft releases with a `vMAJOR.MINOR.PATCH` tag prefix, the highest numeric core carrying an ARM64 APK asset (`adbwire-android-arm64.apk` or `adbwire-android-arm64-debug.apk`), a bounded asset size and a GitHub `sha256:` asset digest. Suffixes such as `-dev` are ignored when comparing versions. Missing or malformed assets, digests, oversized responses and network errors produce an unavailable state rather than an update offer. The current installed version comes from Android's `versionName`; release tags must be paired with an increased APK version code in `pubspec.yaml`.

The UI shows the release tag, asset size and release notes, then asks for confirmation before downloading. Kotlin constructs the release asset URL from the validated tag and asset name, restricts HTTPS redirects to GitHub hosts, downloads `SHA256SUMS` and requires its entry for the APK to match both the GitHub API digest and the digest passed by Dart. The APK is streamed to cache with bounded size and progress events, verified by SHA-256, checked for the adbwire package name, a strictly greater `versionCode` and a matching signing certificate when available, then written to a `PackageInstaller` session. This download is not a foreground service and does not resume after process death. Android's own confirmation appears through an explicit non-exported result receiver; no silent install or reboot is performed. `REQUEST_INSTALL_PACKAGES` is declared in the manifest; when it has not been granted the UI offers `ACTION_MANAGE_UNKNOWN_APP_SOURCES` and does not start a download. A package signed with a different certificate is rejected before installation; Android also enforces signature matching.

**Host evidence:** Flutter unit and widget tests cover release selection, numeric version ordering, missing/oversized/mismatched metadata, confirmation, permission and progress UI. Kotlin compilation and the ARM64 debug APK build succeed. A host-side live check against the public GitHub Releases API returned `v0.0.2-dev` as available for `0.0.1` and up to date for `0.0.3`.

**Device evidence (physical test phone, API 30, ARM64):** Through a direct ADB connection to the existing adbd listener, the debug `0.0.3+3` baseline APK was installed over `0.0.1+1` with app data preserved. Settings showed `Installed 0.0.3`; before a proxy was available, the same network's TLS block to GitHub produced the fail-closed `Update check unavailable` state. With the user's VPN/proxy active (`VPN · IPv4 · Android validated · Unmetered`), Check reported up to date for `v0.0.2-dev`. A temporary `v0.0.4-dev` prerelease containing a `0.0.4+4` APK (SHA-256 `fee7d38cac7b4c25190231495ec4f4cacfa7c02672b5be1663ef5adbcdfb4a4d`) and `SHA256SUMS` made the UI show `v0.0.4-dev available · 111.7 MB` and the confirmation dialog with release notes. The first install attempt correctly returned `Allow app installs`; `Open settings` opened Android's per-app Install unknown apps screen, and enabling it set `REQUEST_INSTALL_PACKAGES: allow`. Retrying streamed the APK through `cache/updates/update.apk.part` to `update.apk` (117,122,880 bytes), then Android's OEM PackageInstaller showed `Version: 0.0.4 (0.0.3 has been installed)` and `Size: 112 MB`. Confirming the system prompt installed `versionCode=4` / `versionName=0.0.4`, preserved `device-agent.json`, `local-adbd-port` and `agent/`, and cleared `cache/updates/`. Reopening the app showed `Installed 0.0.4` and a subsequent Check reported up to date. The temporary release and tag were removed after verification.

**Limits:** This covers one API 30 device over a VPN/proxy path with the same debug signing key. Signature-mismatch rejection, cellular-only update checks without a proxy, interrupted-download recovery across process death and other Android versions remain unverified. The release workflow and current debug signing key are unchanged; debug builds can only update builds signed with the same debug key.

## Baseline

The connected API 30 phone reports arm64 support and wireless debugging enabled. Host-side ADB discovery returned no entries despite an active connection.

## On-device diagnostic (0.0.1, API 30, ARM64)

The ordinary debug app launched on a physical phone. In separate five-second NSD windows, the Flutter UI reported one distinct debugging advertisement and zero pairing advertisements. The native pairing screen was closed; this is a baseline, not a failed pairing test. Neither test opened an ADB socket.

### Local address check

Two attempts using a shared discovery and resolution listener failed to resolve. Use separate listener instances for overlapping NSD operations. After that change, two consecutive runs each saw one debugging announcement. The resolved address matched an active local interface, and the displayed port matched the existing host ADB connection both times.

The app does not read the host's ADB state. The comparison was performed separately. This is evidence for local discovery on one device, not authentication or proof that an ordinary app can open a socket to adbd. See the separate one-shot TCP result above. Pairing, forwarding and cellular operation remain unverified.

### JNI verification

The ARM64 debug APK contained libadbwire.so and passed signature verification. On API 30, two consecutive diagnostic runs returned the Rust core version (0.0.1-dev) and the same local port as the active host ADB session. Kotlin supplies raw addresses and interface metadata, Rust validates the candidate, and Pigeon returns only the diagnostic report to Dart. No ADB socket was opened by the app.


## Wi-Fi hotspot with cellular relay split

Android Wireless debugging requires a Wi-Fi or Ethernet network even when mobile data is available. To use a local-only Wi-Fi hotspot (for example from another device without internet access), the device agent separates the two networks:

- **Local ADB:** `LocalDebuggingConnector` still discovers `_adb-tls-connect._tcp.` through NSD and revalidates each endpoint. When the default network is cellular, it finds the Android `Network` that owns the local Wi-Fi address and binds the local ADB socket to that network before connecting to the loopback/local address. It does not use the relay network for local ADB.
- **Relay:** Rust `DeviceRuntime` accepts an optional platform relay connector (`with_relay_provider`). On Android, every control and per-stream outbound relay connection calls Kotlin `openRelaySocket(host, port)`, which selects a network and transfers a connected fd back to Rust. The process default network is never changed.
- **Selection policy:** `DeviceNetworks.relayNetwork` keeps the active default network when it has validated internet access (for example Wi-Fi with internet, cellular, or a validated VPN). Otherwise it selects a validated cellular network with internet capability, then any cellular network with internet capability, and finally the default network. `openRelaySocket` binds the socket to that network, resolves the configured relay hostname on it, connects with a 4-second timeout, and fails closed with no fallback to a different network. Host and port are bounded and come only from the private `device-agent.json`; no Flutter or arbitrary host/port API is exposed.
- **Lifecycle:** start the hotspot connection, enable Wireless debugging, then start the device agent. Network selection happens when each outbound connection is opened; changing networks may drop the active relay connection and requires restarting the device agent until automatic reconnection is implemented.
- **Limits:** the local ADB path still depends on Android Wireless debugging and its NSD advertisement. The split does not make Wireless debugging work with cellular data alone, and it does not bypass Android's native ADB authorization. The relay's TLS identity and host approval checks are unchanged. The socket policy binds only relay connections to cellular; the local ADB socket is bound only to the local interface address. Physical validation was completed on a physical API 30 test phone: its default active network was an unvalidated Wi-Fi hotspot (`192.0.2.0/24`, `everValidated:false`, no `VALIDATED` capability), while cellular LTE (`198.51.100.0/30`) was validated. After installing the new debug APK and enabling Wireless debugging, the device agent registered its control connection at the public relay, the in-app approval overlay was approved, and stock `adb -s 127.0.0.1:15667 shell` returned `split-wifi-sim-ok / SDK 30`. USB was used only to install and observe the device; no USB data path, `local-adbd-port` file or `adb tcpip` listener was used. The temporary host ADB server ran on port 5041. After that, with the USB cable removed and only an in-app approval click, a fresh host ADB server on port 5042 connected to `127.0.0.1:15667` and returned `no-usb-split-ok / SDK 30`, confirming the split path without USB. Other Android versions and automatic network-change recovery remain unverified.

### VPN and proxy coexistence

With a VPN app active on a physical API 30 test phone (VPN interface, transport `WIFI|VPN`, all app UIDs routed), Relay control registration and per-stream Relay connections continued to work. Android rejected `Network.bindSocket` to the underlying Wi-Fi network with `EPERM` while the VPN owned the default network, which previously made the local ADB leg fail with `forward:Local`. The endpoint now falls back to an unbound socket when that bind is refused, while still revalidating `isLocal()` and binding the source address to the validated local interface IP before connecting; failures still fail closed. A full in-app approval with the VPN active then returned `vpn-relay-ok / SDK 30` through the public Relay. USB was used only to keep adbwire in the foreground and tap Approve during this automated check; the host ADB data path was the local bridge endpoint.
