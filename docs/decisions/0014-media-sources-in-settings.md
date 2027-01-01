# 0014: Media sources are managed in Settings

Status: accepted 2026-12-17 (the user: "Media sources should be in settings ... add and
remove media sources and configure and edit existing ones"; "The folders section should not
be present in explore").

## Context

Until now a network share was a build option (`TERN_MEDIA_MOUNT`) that `tern-shell`'s recipe
turned into systemd `.mount`/`.automount` units inside the image. Changing one meant a new
image. `tern-shell` runs sandboxed and must never write to a share, so it cannot create
mounts itself.

## Decision

1. **The list of sources is data on the box**, `/storage/.config/tern-sources.conf` (INI, one
   `[name]` section per source: `type=nfs|smb`, `host=`, `path=` (the export or the share and
   path), `user=` (smb, optional; none = guest)). `name` is the folder under
   `/storage/network/` (letters, digits, `-`, `_`, `.`, not starting with a dot, at most 48).
   Passwords are in their own file, `/storage/.config/tern-sources.secrets` (mode 600, INI,
   `[name]` `password=`); nothing reads a password back: not the core's answers (only "set"),
   not logs, not the UI.
2. **The image's seed.** `TERN_MEDIA_MOUNT` now writes `/usr/share/tern-shell/sources.conf`
   (same format, names from the last path component as before) instead of units. The
   effective list is the user's file when it exists (even empty), else the seed. The first
   change made in Settings writes the whole effective list to the user's file. Since 2026-12-31
   `tern-shell` writes it at its first start with a seed, line for line as it is, so that a
   later image without those sources takes none away; nothing is mounted anew for it.
3. **A root helper, `tern-sources`** (package `tern-sources`, like `tern-timezone`): a oneshot
   service at boot and whenever `tern-sources.conf`/`.secrets` change (a `.path` unit). It
   validates the list, writes `storage-network-<name>.mount` / `.automount` into
   `/run/systemd/system/` with the same options the recipe wrote (read-only fixed, no option
   changes it: `ro,nosuid,nodev,noexec,noatime,soft`, the same NFS/CIFS extras; SMB with
   `credentials=/run/tern-sources/<name>.cred` (0600) when a user is set, else `guest`),
   reloads systemd, starts new automounts, and stops and removes those no longer listed or
   changed. An invalid entry is skipped and written, with why, to
   `/run/tern-sources/errors` (`name<TAB>reason`). **Mounted on first access, never at boot.**
   Started again at each change of the list or of the passwords by two path units, a file
   each (2027-01-01): one unit watching both loses changes of the list while there is no
   passwords' file, so a second NFS source waited for the next start.
   The core looks again after each change and writes the list once more while a source has
   nothing set up for it ("Not connected yet").
4. **The core** (`tern-api` module `sources`): `SourcesRequest::{List, Add, Update, Remove}`
   and events; the core only writes the two files (atomically, same directory, mode as
   above) and reads state: from `/proc/self/mountinfo` (mounted), the helper's errors file,
   and its own scan (a place offline). It never mounts, never spawns the helper, never
   writes to a share. A source's state: `Mounted`, `Waiting` (automount set, not yet
   reached), `Offline`, `Invalid(reason)`. Removing a source drops its titles from the
   library at once (Tern-side; the files are never touched).
5. **The UI**: Settings gets a section **Media sources**: the sources with their state, an
   "Add a source" row, an editor per source (type, host, path, name, user, password through
   the on-screen keyboard; a secret password shows as set/not set), Remove with the film's
   OK-twice confirmation, and **Browse**, which opens the folder browser at that source (the
   browser stays; its entry moves here). Explore has no Folders row.

## Consequences

- No share is ever writable: the helper is the single place the options live, and a test
  proves `rw` can't appear.
- An image still can carry sources (a personal one), now editable on the box.
- Changing the list needs no reboot; the next access mounts.
