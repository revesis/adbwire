# adbwire Android client

A native Android app: Java and XML views for the UI, Kotlin for the foreground service, networking and updates, Rust for transport and authorization. The Gradle project is in `android/`. The minimum version is API 30; builds target ARM64.

## Screens

- **Home** shows the relay connection of the device agent with Start and Stop, the default network and the local ADB daemon. Refreshing the daemon runs a passive discovery only when the state is still open. A card appears when wireless debugging needs attention.
- **Devices** lists the bridge host pinned at enrollment. Tap it for the full fingerprint and key. **Policy** offers **Ask every time** (default), **Allow while running** (this agent run only) and **Block host**. A missing trust file means ask every time; a corrupt or unsafe one fails closed with an explicit message.
- **Settings** holds appearance, enrollment by QR code or file, app updates and version details.
- **Diagnostics** runs debugging or pairing discovery, the one-shot local TCP test, the 90-second Rust timer and the offline approval rehearsal.

A host request opens a dialog over any screen of the main activity. Only its Approve or Deny button answers it. Pausing the app closes the dialog without approving.

## Rules the UI keeps

- Discovery is passive and needs a tap. TCP is tested once, after a separate confirmation, and only against a freshly rediscovered endpoint on this phone. The UI never supplies an address.
- Results that arrive after a pause or a network change are discarded. Nothing is retried automatically.
- The network card describes the Android default network, not relay connectivity.
- Enrollment payloads are bounded before parsing. The enrollment file is deleted when enrollment fails.
- An update check needs a tap and only offers a newer release with a compatible APK and a SHA-256 digest. Installation needs a confirmation in the app and another from Android. See [release requirements](../docs/development.md#android-debug-build).

## Structure

`AppModel` holds all state and decisions and survives activity recreation. `ScreenRenderer` projects it onto the views, and `MainActivity` wires input, dialogs and Android results. `Backend` is the only way to the platform: `AndroidBackend` implements it and tests use `FakeBackend`.

Run `scripts/check-app.sh` from the repository root for host tests and lint. Set `ADBWIRE_SCREENSHOTS` to a directory to save a PNG of each screen during the tests.
