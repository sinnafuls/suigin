# Releasing

A version tag builds a **draft** release. Nothing is published until you press Publish. An ordinary push to `master`
releases nothing.

The workflow runs four jobs, so that the keys are never where third-party build scripts run:

| Job | Has | Does |
|---|---|---|
| `preflight` | the `release` environment | fails at once if the public or secret key is missing; checks out nothing |
| `build` | no environment, no secrets | tests, then `package.ps1 -BuildOnly` |
| `sign` | the `release` environment | takes the built programs, Authenticode-signs them, makes the zip and installer, signs `update.json`; runs no cargo |
| `draft` | the only write permission | makes the draft; runs no code from the repository |

The tools it downloads (cargo-deny, minisign, Inno Setup) are pinned by SHA-256 in `.github/scripts/get-tool.ps1`.

## Once: the update key

Updates are signed with a minisign key. Builds without its public half have updates switched off.

1. Download minisign from its [releases](https://github.com/jedisct1/minisign/releases) (2.0.1 is what CI uses) and
   make the key pair on a trusted PC, outside any repository:

   ```powershell
   minisign -G -p suigin.pub -s suigin.key
   ```

   Give it a strong password. Keep `suigin.key` and the password in a password manager and an offline copy.
   **Never commit it.** A lost or leaked key means installed copies can no longer be updated safely: they accept only
   this one.
2. On GitHub, open `sinnafuls/suigin`, **Settings**, **Environments**, create `release`. Under deployment branches and
   tags, allow only tags matching `v*`. Adding yourself as a required reviewer makes each release wait for you: it asks
   twice, for `preflight` and again for `sign`.
3. In that environment add:

   | Kind | Name | Value |
   |---|---|---|
   | Variable | `MINISIGN_PUBLIC_KEY` | the second line of `suigin.pub` |
   | Secret | `MINISIGN_SECRET_KEY` | the whole of `suigin.key`, both lines |
   | Secret | `MINISIGN_PASSWORD` | the password |

4. Under **Settings**, **Code security**, turn on **Private vulnerability reporting** (SECURITY.md links to it).
5. Under **Settings**, **Rules**, restrict who may create `v*` tags.

## Optional: Authenticode

With a code-signing certificate, add the secrets `WINDOWS_CERTIFICATE_BASE64` (the `.pfx`, base64) and
`WINDOWS_CERTIFICATE_PASSWORD` to the same environment. Without them releases are unsigned and Windows warns about an
unknown publisher. This needs a certificate whose key can be exported; hardware and cloud keys need other steps.

## Each release

1. Set `version` under `[workspace.package]` in `Cargo.toml`, run `cargo build` so `Cargo.lock` follows, and move
   the changelog's Unreleased entries under the new version and date.
2. Merge to `master` and wait for CI to pass.
3. Tag and push: `git tag v0.1.0` then `git push origin v0.1.0`. The tag must equal the version.
4. Check the draft: the zip, the setup, `update.json`, `update.json.minisig` and `SHA256SUMS.txt`. Try them.
5. Publish it, not as a pre-release. The updater reads GitHub's "latest release", which skips drafts and
   pre-releases.

Do not rename the files or edit `update.json`: the signature covers the names, sizes and hashes.

## Building your own

A fork gets its own repository name automatically in the release workflow. For a local build with updates on, set
`RAM_UPDATE_PUBLIC_KEY` (and `RAM_UPDATE_REPO` as `owner/name` if not this repository) before building.
