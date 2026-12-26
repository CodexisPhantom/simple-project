# Release runbook

How a version of SixM gets to the players. The decisions are in
[ADR-0027](decisions/0027-release-signing.md) and [launcher.md §7](launcher.md#7-updates); this page is the
steps.

Nothing here has been run for real yet: there is no root key, no update server and no code signing
certificate. The workflow stops at the first of them that is missing.

## Before the first release

1. **Root keys.** Each of the two maintainers makes an Ed25519 key on their own hardware token. Put the two
   public keys into `TRUST_ANCHORS` in `crates/adapters/layers/src/manifest.rs`, in one pull request that
   both approve. A launcher built before that accepts no manifest.
2. **Update server.** Choose the address (launcher.md, open question 13) and set it as the repository
   variable `SIXM_UPDATE_URL`. It serves `channels/<channel>/` as plain files over HTTPS.
3. **Environment.** Make the GitHub environment `release` with both maintainers as required reviewers, and
   allow only tags in it. Without required reviewers the release key is open to every workflow.
4. **Release key.** Follow "A new release key" below.
5. **Code signing** ([ADR-0036](decisions/0036-windows-code-signing.md)). The workflow does not do it yet.
   It belongs between the comparison of the two builds and the hashes. `stable` waits for it. The bundle is a
   zip, so signing means: sign `sixm-ui-helper.dll` and `bootstrap.exe` with the same certificate, and pack
   the zip again from the signed two.

## What a release is made of

[`release-build.yml`](../../.github/workflows/release-build.yml) builds these, twice, and both have to be the
same. CI builds them for every pull request with the same steps, and checks that the launcher's code takes a
manifest over them.

The linker for Windows takes the ID that joins a program to its PDB from the PDB, and that one is not the
same twice (a temporary folder of the compiler is named in it). So the build makes the ID from the program
and writes it into both (`cargo xtask debug-id`), before anything is packed or signed.

| File | What it is | In the manifest |
|---|---|---|
| `sixm-client-<version>.dll` | the client for Windows | `[client]` |
| `sixm-cef-<CEF version>+<protocol>.zip` | the browser bundle for Windows: the CEF of `data/cef.toml` and our helper, each file packed with xz (about 140 MB; packing it takes two minutes) | `[cef]` |
| `sixm-launcher-<version>-windows-x64.exe` | the launcher for Windows | `[launcher]` |
| `sixm-launcher-<version>-linux-x64` | the launcher for Linux, which replaces an installed one | `[launcher]` |
| `sixm-launcher-<version>-linux-x64.tar.gz` | the download for a new player on Linux | no |

The signing job adds `manifest.toml`, `manifest.toml.sig`, `SHA256SUMS`, `dependencies.txt`, `LICENSE` and
`THIRD_PARTY_LICENSES.txt`.

Not built yet: the client for PengVIn (its helper is still missing) and the browser bundle for Linux.

A player who has the browser bundle keeps it until its version changes: a new CEF, or a new `PROTOCOL` in
`crates/adapters/ui-cef/src/wire.rs`. A helper that changed for another reason, such as a security fix, reaches
them only if that number was raised.

The update server has to serve a `+` in a file name as it is written.

The library of the helper (`sixm-ui-helper.dll`) and CEF's `bootstrap.exe`, which is `sixm-ui-helper.exe` in
the bundle, are both **unsigned**. CEF starts nothing when only one of the two is signed, and
`cargo xtask cef-bundle` refuses such a pair.

## A release

1. Raise the version in `Cargo.toml`, merge, and push the tag `v<version>`.
2. Run the workflow *Release* with that tag and the channel `beta`. It builds the tag twice and stops if the
   two builds differ, then waits for the approval of a maintainer. For the very first manifest of a channel
   tick "The channel has no manifest yet". Never tick it because the server does not answer: the numbers
   would begin again, and every launcher would refuse them.
3. Download the artifact `release-beta`. Compare `SHA256SUMS` with the log of the build jobs. Download
   `symbols-one` of the same run too and keep it with the release: only with these PDBs does WinDbg read a
   crash dump of it, and GitHub deletes the artifact after 90 days.
4. Copy the files to `channels/beta/`: first everything else, `manifest.toml.sig` and `manifest.toml` last.
   Between those two a launcher sees a wrong signature, says so and changes nothing. If `revoked.sig` is
   there, it stays.
5. Start a launcher of the version before on `beta`. It has to offer the update and install it.
6. After the exit test, run the workflow again with the same tag and the channel `stable`. It refuses files
   that are not the ones in `beta`.

A manifest is good for 30 days. Without a new version, run the workflow again with the same tag before that:
it makes the next number for the same files.

## A new release key

After 60 days, 90 at the latest, and at once after a leak.

1. On an offline machine: `openssl rand -base64 32 > release.key`.
2. `cargo xtask release certificate --root <key id> --release-key release.key --days 90 --out certificate`
   writes 57 bytes. The key id is the one of the root key that is going to sign.
3. Sign those bytes with the root key. With a PKCS #11 token:
   `pkcs11-tool --sign --mechanism EDDSA --input-file certificate --output-file certificate.sig`.
   The result has 64 bytes.
4. In the environment `release`: the secret `SIXM_RELEASE_KEY` is the content of `release.key`, the variable
   `SIXM_RELEASE_CERTIFICATE` is `base64 < certificate`, and `SIXM_ROOT_SIGNATURE` is
   `base64 < certificate.sig`.
5. Delete `release.key`. Nobody needs it outside the environment.
6. Run a `beta` release. The tool checks the chain as the launcher does before it writes anything.

## Taking a release key back

1. Get a `manifest.toml.sig` that the leaked key signed, and the `revoked.sig` of the server if there is one.
2. `cargo xtask release revocation --root <key id> --leaked manifest.toml.sig --previous <revoked.sig|none>
   --out list` writes the bytes to sign and prints the ids of all keys on the list. Compare the last one with
   the key that leaked: a key that is on the list never signs again.
3. Sign `list` with the root key, as for a certificate, into `list.sig`.
4. `cargo xtask release revoke --list list --root-signature list.sig --out revoked.sig` checks it as the
   launcher does and writes the file.
5. Copy `revoked.sig` to `channels/beta/` and `channels/stable/`, and leave it there for good. The server has
   to answer 404 for this file as long as there is none, and not 403.
6. Start a launcher. Until there is a manifest of the new key it says that the release key was revoked.

## When something is wrong

- **The release key leaked.** Delete the secret, take the key back as below, make a new key as above, and
  release both channels at once. A launcher that never gets the list trusts the old key until its certificate
  ends. Compare everything that is on the update server with the logs of the build jobs.
- **A root key leaked.** There is no way to tell the installed launchers. Release a launcher without that key
  in `TRUST_ANCHORS`, publish its SHA-256 on the page of the release, and tell the players to download it
  by hand. Take the update server offline until then.
- **A root key is lost, and nobody has it.** The other root key signs the next certificate. The next launcher
  gets a new second key, and `retires_after` for the lost one.
- **A manifest or a certificate ran out.** Players keep what they have, and can play. Make a new certificate if
  that is the one, and run the workflow again. The number goes up as always. Never set a clock back.
- **The two builds differ.** The log names the file. Look for a path, a time or a build id that got into it. Do
  not release one of them.
- **Antivirus reports a file.** Keep the SHA-256 and the name of the product. The submissions and their log are
  M5-021.
