# Security

## Reporting a problem

Report it privately, through
[GitHub's private vulnerability reporting](https://github.com/sinnafuls/suigin/security/advisories/new)
(the repository's **Security** tab, **Report a vulnerability**). Do not open a public issue or pull request for it.

Say which version or commit you used, what an attacker needs, what they get, and how to reproduce it with made-up
data. **Never send a cookie, a password, a login code, a token, `vault.ram` or any other account file**, not even a
private report. If you think one of yours has leaked, sign out of all sessions on Roblox and change your password
first.

Only the newest release gets security fixes. There is no bounty.

## What counts

- A cookie, password, ticket, login code or token reaching a log, an error message, a crash report, a file in clear
  text, or any server other than the one it is for.
- Reading accounts from the vault without being the Windows user, or without the vault password.
- Losing or silently corrupting the account file.
- Getting the updater to install something the project did not sign, or an older version.
- Using the local API without its token, or from a web page.
- Running code, or writing outside the intended folders, through a crafted file, link, server reply or update.

Not counted: anything that needs an attacker who already runs code as your Windows user (see below), a rule of
Roblox's that the program's features may run against, and vulnerabilities in Roblox itself.

## What the vault protects against, and what it does not

The account file is encrypted with XChaCha20-Poly1305, and changes to it are detected. You choose how its key is
protected.

| | Windows sign-in (DPAPI, current user) | Password (Argon2id, 64 MiB, 3 passes) |
|---|---|---|
| The file copied to another PC or read by another Windows user | Protected, unless they have your Windows credentials | Protected as far as the password is strong |
| A program running as you | **Not protected**: it can ask Windows to decrypt the file | The file alone is not enough; see the next list |

Neither choice protects against:

- malware running as you while the program is unlocked: it can read the program's memory, log the password as you
  type it, or use the program;
- an administrator of the PC;
- your own copies of a cookie, for example on the clipboard;
- the one-time ticket in the command line or launch link that starts a Roblox client, which other programs you run
  can see;
- old data: the last 10 versions are kept in `backups`. A removed account stays in them until they are rotated out.
  Changing the vault password changes the backups too, and Suigin names any it could not change. Files set aside
  when recovering from a damaged vault keep their old protection until you delete them.

If you turn on the third-party captcha solver, the account's full cookie is sent to the address you save. Whoever
runs it can sign in as that account.

A file imported from the original Roblox Account Manager is never changed. It stays on disk with whatever protection
it had; delete it yourself when you no longer need it.

A Windows-sign-in vault cannot be opened after reinstalling Windows or on another account. A forgotten vault
password cannot be recovered.

## Downloads

Updates are checked against the project's minisign key before they are opened or run. A first download is only as
trustworthy as where you got it: use this repository's releases and compare `SHA256SUMS.txt`. Releases are not
Authenticode-signed unless the release notes say so, so Windows may warn about an unknown publisher.
