# 0017: Setup from a phone, the first-boot wizard, and SSH's choice

Status: accepted 2026-12-18 (the user: "lets do the phone setup. this should also be the
default setup method in the first boot wizard. with an option to continue on-tv. it should
also include choosing if ssh is turned on or off, and if on, ask if the default password
should be changed. default ssh user/pass should remain root/tern and should not be forced to
be changed, but should be highly encouraged.")

## Context

Keys (TMDB 32 characters, MDBList, Radarr and Sonarr 32 each), share addresses and passwords
are long to type with a TV remote, and images built by others carry none of the user's. The
box has no first-boot flow: it starts on Home with whatever the image seeded. SSH is on by
default (`tern-sshd-defaults`) with LibreELEC's root login and Tern's `ROOT_PASSWORD="tern"`,
which anyone can look up; nothing in Tern turns it off or changes the password.

## Decision

1. **The setup page.** On request of a UI (a setup session), the core serves one small page
   at `/setup` for a phone or computer on the LAN, from a server of its own, as light as it
   can be (the user: "ultrlightweight, bare minimum, and make sure it only ever runs when
   invoked from the frist boot wizard, or from a setup-wizard button in the settings"):
   - Its own thread and socket on port 8377, apart from ADR-0016's listener (8376, unchanged):
     bound only when a session starts, closed when it ends; nothing of it exists otherwise.
     Only the wizard and Settings' "Setup wizard" button start a session; no other path.
   - Bare minimum: GET the page, POST a form; one connection at a time, closed after each
     answer; the page small (about 12 KB), no assets, no script.
   - The session lives while the UI's setup screen is open, at most 10 minutes; then the
     server is gone. One session at a time.
   - A one-time code: 6 digits from the OS's random source, new per session, in the QR
     code's URL (`http://<box>:8377/setup?code=NNNNNN`) and shown on the TV for typing.
     Every request carries it; 5 wrong codes end the session.
   - Only private source addresses (IPv4 RFC 1918, IPv6 ULA/link-local); bodies at most
     64 KiB; `Cache-Control: no-store`; no outside resource (no CDN, font or script from
     elsewhere); works without JavaScript (forms posted).
   - Each form is answered where it was sent from (2027-01-01): its address names its section
     (`/setup#radarr`), so the browser shows the new page there and not at its top, and what
     came of it is said in that section. No script is needed for it.
   - **Write-only for secrets:** a key or password is never sent back to the page, the TV,
     a log or the API: the page shows "set (…last 4)" or "not set". Addresses and other
     plain settings are shown and editable.
   - Sections: media sources (add/edit/remove, as Settings › Media sources), TMDB key,
     MDBList key (optional), Radarr and Sonarr (address, key; optional), SSH (point 4),
     WireGuard (ADR-0020; optional). Each save is checked at once (TMDB answers with the key,
     Radarr's status, a source mounts) and the result shows on the page and on the TV.
   - Radarr's and Sonarr's sections offer the Tern helper, ADR-0016's notification entry
     (2027-01-01), once their address and key are set: the first button shows what would be
     added and changes nothing, the second adds it; later it is checked, updated or removed
     there. The same request as Settings' dialog makes, with all of its checks.
   - WireGuard's section (2026-12-21) takes a config as a `.conf` file or as pasted text, and
     turns it on, off or removes it. Its form is the only one with a file, so the only one in
     `multipart/form-data`, with the same limits. Its save isn't waited for: the page says
     "Saved. Connecting" and a button shows the state then. The config is never shown again,
     only its server's address and the state.
   - The page's address is the box's on the LAN, also with the tunnel up: its own toward the
     LAN's router (the main table's default route on an Ethernet-type interface), never the
     tunnel's.
   - Plain `http` on the LAN: each value crosses the network once, as Tern's own calls to
     Radarr already do; a certificate on a LAN box would only bring browser warnings.
2. **The QR code** is Tern's own encoder (byte mode, error correction M, versions 1 to 10,
   the mask chosen by the standard's penalty rules), in the core as plain Rust: the workspace
   depends on `libc` only and the image's build fetches no crates. Its output is checked
   against reference matrices made once with a reference generator and kept as fixtures.
   The UI draws the matrix it is given (with its quiet zone), large enough to scan from a
   sofa.
3. **The first-boot wizard** (GPU UI over the core's API):
   - Shown at start until setup is done (`setup.done` in the box's settings). A box that
     already has settings or media sources when this version first starts is taken as set
     up (no wizard on an update). Settings › System offers a "Setup wizard" button that runs it again.
   - Steps: welcome; "How would you like to set up Tern?": **Use your phone (recommended)**
     (focused) or **Continue on the TV**; then the setup, by phone (the QR screen, with the
     results arriving as the phone saves; "Continue on the TV" stays offered) or on the TV
     (the same sections as screens of the existing settings rows and on-screen keyboard);
     then SSH (point 4) unless done on the phone; then a summary and Finish.
   - Every section but SSH's choice can be skipped and done later in Settings.
4. **SSH's choice**, in the wizard (TV or phone) and in Settings › Network:
   - "SSH lets a computer on your network control this box. Most people don't need it."
     **Off** or **On**.
   - On: "SSH's login is root / tern, which anyone can look up. Change the password?
     (strongly recommended)" **Change password (recommended)** (focused) or **Keep the
     default**. Never forced. A new password: at least 8 characters, typed twice (on the
     phone, or the TV's keyboard).
   - While SSH is on with the default password, Settings › Network shows a warning line
     and the action to change it; the wizard's summary says so too.
   - Since 2026-12-31 (ADR-0025) the box's shared folders open with the same login, SSH on or
     off: the change is offered, and the warning shown, with SSH off too.
   - The user and default stay root / tern (`ROOT_PASSWORD`); the image's SSH default stays
     as it is until the wizard's choice.
   - Applied by a root helper, `tern-ssh` (package `tern-ssh`, like `tern-timezone` and
     `tern-sources`): SSH on or off through LibreELEC's own files
     (`/storage/.cache/services/sshd.conf` / `sshd.disabled`) and `sshd.service`; a new root
     password hashed with busybox's `cryptpw -m sha512` (this build has no `chpasswd`)
     into root's line of LibreELEC's `/storage/.cache/shadow`, which survives updates; the password reaches the helper on its standard input or a
     0600 file in `/run` deleted at once, never on a command line or in a log. The helper
     reports whether SSH is on and whether the password is still the default: the public
     default (installed 0600 only when `ROOT_PASSWORD` is Tern's public "tern"; a private
     value installs nothing and the answer is "unknown") hashed with root's own salt from
     `/storage/.cache/shadow` and compared. (Comparing with the image's `/usr/cache/shadow`
     failed: each build salts the default anew, so an updated box read "changed".)

## Consequences

- The page's words live in the core (`tern-host`'s setup page), an exception to ADR-0011's
  rule that words belong to the UIs: the page is served by the core to a browser, with no
  Tern UI in between.

- No key, address or password needs the remote unless the user chooses the TV.
- Anyone on the LAN who can see the TV during setup could use the page while it is open;
  that is the same trust as the remote.
- Port 8377 is open only during a setup session; ADR-0016's listener (8376) is unchanged.
- Existing boxes (the developer's) see no wizard; "Run setup again" shows it.
