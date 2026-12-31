# 0025: File sharing opens with SSH's login

2026-12-31. Status: accepted. LibreELEC's Samba server ran by default and shared, with no
password, guests mapped to root and writable, among others `/storage/.config` (Tern's settings
and keys, WireGuard's private key, the backups) and `/storage/.update`: anyone on the LAN could
read them, change them or leave an update there. Asked for by the user: file sharing stays on,
but opens only with the admin's login, the same as SSH's, and can't be browsed as a guest.

## Decision

1. **The login** is `root` with SSH's password, for every share and for the list of shares. No
   guest, no anonymous session: `map to guest = Never`, `guest ok = no`, `guest only = no`,
   `restrict anonymous = 2`.
2. **Enforced on smbd's command line** (a drop-in for LibreELEC's `smbd.service`, from
   `tern-ssh`). `--option` overrides every `smb.conf`, per share too: the image's, an owner's
   `/storage/.config/samba.conf`, and what LibreELEC's `samba-config` adds (guests unless its
   `SAMBA_SECURE`, on every box by default; a USB drive's share). So boxes already installed
   are closed at their next update, and no file on `/storage` opens them again. No LibreELEC
   file is patched.
3. **One password.** `tern-ssh set-password` sets both. Samba can't check the shadow file's
   crypt hash, so it has its own NT hash, kept in `/storage/.cache/tern-ssh/smbpasswd` (0600
   root, in no share) with the shadow hash it was made beside; never the password. smbd reads a
   copy in `/run` that holds the account only while root's hash is still that one. The image
   carries the NT hash of the build's `ROOT_PASSWORD` (0600), which covers the public default
   and a private build's password on the box it was flashed to.
4. **Where the password isn't known, nobody logs in,** never the default: a password changed
   before this version, or by hand with `passwd`, until it is set once with Tern's own change
   (`tern-ssh status` says `sharing=password-needed`). A private build's box that is updated
   rather than flashed is in this case too.
5. **On the wire:** SMB2 or later, signing required, encryption where the client can.
6. **The shares** are LibreELEC's whose folders Tern has: `Update`, `Videos`, `Configfiles`,
   `Logfiles`, `Backup`, and one for each USB drive (`distributions/Tern/packages/samba/`).

7. **On screen:** the wizard offers the password's change, and it, Settings and the phone's page
   warn of the default one, while SSH is on or the box has shares. Settings and the phone's page
   also say when the shares wait for the password to be set again (`SshSharing`,
   `tern-api/src/setup.rs`); the wizard doesn't. The phone's page sets a new password with SSH
   set to Off too.

## What it doesn't do

- No limit on guessing: sshd has OpenSSH's per-source penalties, smbd nothing like them. With
  the public default password there is nothing to guess: whoever knows Tern logs in, to SSH
  and to the shares alike, until it is changed.
- Who is connected stays connected when the password changes, as over SSH.
- The NT hash is unsalted and as good as the password to an SMB client. Whoever reads it off
  the box is root there already; a private build's image, which carries it, is personal.
- The names are still announced (mDNS, WSD, NetBIOS), and `nmbd` and `wsdd2` run as before.
