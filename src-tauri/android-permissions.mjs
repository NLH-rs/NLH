// Wry requests these at runtime for getUserMedia. Keep both devices optional.
import { readFileSync, writeFileSync } from 'node:fs';

const path = 'gen/android/app/src/main/AndroidManifest.xml';
const manifest = readFileSync(path, 'utf8');
const anchor = '<uses-permission android:name="android.permission.INTERNET" />';
if (!manifest.includes(anchor)) throw new Error('Unexpected Tauri Android manifest');

const entries = [
  '<uses-permission android:name="android.permission.CAMERA" />',
  '<uses-permission android:name="android.permission.RECORD_AUDIO" />',
  '<uses-feature android:name="android.hardware.camera" android:required="false" />',
  '<uses-feature android:name="android.hardware.camera.autofocus" android:required="false" />',
  '<uses-feature android:name="android.hardware.microphone" android:required="false" />',
].filter((entry) => !manifest.includes(entry));
if (entries.length) {
  writeFileSync(path, manifest.replace(anchor, [anchor, ...entries].join('\n    ')));
}
