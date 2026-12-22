# Updater test fixtures

Everything here is for tests only (`tests/updater.rs` and the unit tests in
`src/updater/`). None of it is the release signing key, and nothing here can
sign a real Kimbo release.

- `test.key`, `test.key.pub`: a minisign key pair generated for these tests on
  2026-12-15 with `tauri signer generate --ci -p kimbo-test -w test.key`.
  The secret key's password is `kimbo-test`. The public key file is base64,
  the same form as `packaging/updater.pub`. `tools/sign-update generate`
  makes keys in the same format.
- `payload.bin`: 262144 bytes of fixed filler (the first 262144 bytes of
  `sha256("kimbo-updater-fixture-0")`, `sha256("kimbo-updater-fixture-1")`,
  ... concatenated). Not a real download. It was signed under the file
  name `Kimbo-Next_0.1.4_aarch64.dmg` (the former preview's), which the
  trusted comment still carries; the updater no longer checks that name.
  sha256
  `514e6fe771e0d52bd4cf993547ae46ec24d9804655b410161dd55a38eb03133e`.
- `payload.sig`: its signature, base64 of the minisign `.sig` text, from
  `tauri signer sign -f test.key -p kimbo-test Kimbo-Next_0.1.4_aarch64.dmg`
  run on a copy of `payload.bin` under that name.
- `other.sig`: a signature by the same test key over other bytes stored under
  the same file name. It must never verify the payload above.

To regenerate, run the commands above with a clean environment
(`env -i PATH="$PATH" HOME=<temp dir>`) so no signing variable from the
shell can be picked up, then update the sha256 here and in the tests.

- `app-1.3.0.tar.gz`: a stand-in for a Tauri updater tarball, holding a
  `Kimbo.app` with an `Info.plist` (`CFBundleShortVersionString` 1.3.0) and
  `Contents/MacOS/kimbo`, a two-line shell script (`exit 0`). Not a real
  app and not Apple signed. Made with
  `COPYFILE_DISABLE=1 tar --uid 0 --gid 0 --uname root --gname wheel -czf app-1.3.0.tar.gz Kimbo.app`.
  sha256 `0a708886412c77453e18643841ac89a32d0e4cd79fb4f5bf63f583fa3f6d8fbf`.
- `app-1.3.0.tar.gz.sig`: its signature by the test key, from
  `tauri signer sign -f test.key -p kimbo-test app-1.3.0.tar.gz`.
- `app-2.0.1.tar.gz`: the same app with `CFBundleShortVersionString` 2.0.1,
  packed the same way.
  sha256 `2e3640352ed771dc1ce1e9f8015eb186a97b56aee99a269ae9be012ee8df4f8f`.
- `app-2.0.1.tar.gz.sig`: its signature by the test key, from
  `KIMBO_UPDATER_KEY_PASSWORD=kimbo-test sign-update sign test.key app-2.0.1.tar.gz 2.0.1`
  (`tools/sign-update`).
