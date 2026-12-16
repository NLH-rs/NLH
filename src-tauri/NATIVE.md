# NLH native clients

This is a client, not a bundled poker server. Tauri builds the default client
with `node ../web/build.mjs` before development and packaging, then embeds
`../web/dist/`. It uses the same API, WebSocket connection and browser storage
as the website, but in a separate WebView profile. There is no JS bridge
dependency, native command or plugin to configure.

The independent Cargo and npm locks pin `tauri`, `tauri-runtime-wry` and
`@tauri-apps/cli` to **3.0.0-alpha.7**. The matching published `tauri-build`
is **3.0.0-alpha.5**, not alpha.7. This is prerelease software.

## Local builds

Use Rust via rustup (CI uses 1.100.0), Node 24 with npm, and the
[platform prerequisites](https://v2.tauri.app/start/prerequisites/) for
Wry: WebKitGTK 4.1 on Linux, MSVC and WebView2 on Windows, or Xcode on
macOS. Run from this directory:

```sh
npm ci --ignore-scripts
npm run icons
npm run tauri -- info
npm run tauri -- dev
```

`npm run icons` derives the ignored icons from `../web/favicon.svg`. Run it
again after a logo change. For a release build on the corresponding host:

```sh
npm run tauri -- build --bundles deb
npm run tauri -- build --bundles nsis
rustup target add aarch64-apple-darwin x86_64-apple-darwin
npm run tauri -- build --target universal-apple-darwin --bundles dmg
```

Android requires JDK 21, `ANDROID_HOME` pointing to the SDK (platform `android-37.0`,
build-tools 37.0.0), and `NDK_HOME` pointing to the installed NDK (CI:
28.2.13676358). For iOS use macOS with Xcode, XcodeGen, libimobiledevice
and CocoaPods. Initialize only the desired platform, then build:

```sh
npm run init:android
npm run tauri -- android build --apk --target aarch64

npm run init:ios
npm run tauri -- ios build --no-sign --target aarch64
```

The init scripts generate disposable projects under `gen/`, install Rust
targets and refresh the platform icons. Android init also declares optional
camera and microphone permissions. Apple usage descriptions come from
`Info.plist`. WebRTC, capture, clipboard and external links depend on the
WebView, origin and OS permissions; test on actual devices.

## Deployment

Keep `../web/config.js` and the HTTPS/WSS `connect-src` entries in
`tauri.conf.json` in sync. The API must permit the client origin, including
preflight for Authorization and JSON. Expect `https://tauri.localhost` on
Windows/Android and `tauri://localhost` on Apple/Linux. Verify the Origin
sent by each WebView. Add those two exact values alongside the website
origin in `server.cors_origins`. Do not allow arbitrary `null`
origins. An offline bundle does not provide offline play.

`.github/workflows/native.yml` runs after a successful **Release** on the
tagged commit, using the root Cargo version as a Tauri config override.
It verifies the tag's commit before attaching successful builds to the
existing release. Keep the workflow on the default branch; a manual run
only produces Actions artifacts. Use `source_tag` and a comma-separated
`platforms` list to rebuild selected packages from an existing tag.
A failed platform leaves its download
missing; rerun failed jobs. Uploads require mutable GitHub release assets.

Stable filenames under `https://github.com/NLH-rs/NLH/releases/latest/download/`:

- `nlh-linux-x64.deb` (Ubuntu 24.04 build)
- `nlh-windows-x64.exe` (NSIS, no Authenticode signature)
- `nlh-macos-universal.dmg` (Intel and Apple silicon, no Developer ID or notarization)
- `nlh-android-arm64-unsigned.apk` (requires signing)
- `nlh-android-arm64.apk` (only with release signing configured)
- `nlh-ios-arm64-unsigned.ipa` (device build, not directly installable)

For installable Android releases set repository secrets
`ANDROID_KEYSTORE_BASE64` (base64 of the binary keystore),
`ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS` and `ANDROID_KEY_PASSWORD`.
Keep the same key for upgrades. The workflow verifies the signed APK.
For iOS, signing and provisioning through an Apple developer team are
separate steps; the workflow does not distribute through TestFlight or
the App Store. Unsigned desktop packages may trigger OS security warnings.
