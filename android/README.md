# Iolit for Android

A test version for phones and Android TV, Android 8 and later, without root.

`VpnService` hands the traffic of the phone to `crates/iolit-mobile`. The
engine opens the real connections itself and changes only the first message to
YouTube, Discord and DNS over HTTPS. If a site does not answer, the next strategy is tried
in a new connection before the app notices. When the bypass is
turned on, the app asks YouTube for two small pages to find the strategy early. There is no remote server.

zapret2 itself needs root on Android. Techniques that need raw packets
(`seqovl`, `badseq`, `badsum`) are impossible here; what is left are splits,
reordering, TLS record splits, urgent data and decoys with a short TTL.

## Build

Needs the Android SDK (platform 36, build tools 36.0.0), an NDK, JDK 21 and
the Rust targets `aarch64-linux-android`, `armv7-linux-androideabi` and
`x86_64-linux-android`.

```sh
export ANDROID_HOME=... ANDROID_NDK_HOME=...
scripts/build_android_engine.sh
cd android && ./gradlew lintDebug assembleDebug
```

## Check

`cargo test -p iolit-mobile` runs on the computer. The strategies are checked
on an emulator with root (`adb root`), against a filter in a chain of routers:

```sh
adb push target/aarch64-linux-android/release/iolit-mobile-probe \
  target/aarch64-linux-android/release/examples/route_site \
  scripts/check_android_route.sh /data/local/tmp/iolit/
adb shell sh /data/local/tmp/iolit/check_android_route.sh /data/local/tmp/iolit
```

The emulator's own network answers from the computer and ignores TTL, so
decoys always reach the site there and the engine skips those strategies.

## Updates

The app asks for `android-test.json` when it is opened and twice a day while
the bypass is on, and installs the APK named there. The files lie in the
release `app`, with mirrors in the branch `mirror-android`. Android accepts
only an APK with the same signing key. To publish a version, after its release
exists:

```sh
scripts/publish_android.sh Iolit-X.Y.Z-android-test.apk
```

To try an update without publishing, build with
`-PupdateBase=http://10.0.2.2:8766/` and serve the two files from the computer.

## Known limits

- QUIC to the changed services is refused, apps fall back to TCP.
- Inside the tunnel there is IPv4 only.
- If the process of the app is killed, Android 16 does not start the VPN
  service again, although it is sticky: the bypass stays off until it is turned
  on in the app. "Always-on VPN" in the system settings starts it after a
  reboot, but does not help here.
- Another VPN cannot run at the same time: Android allows one.
