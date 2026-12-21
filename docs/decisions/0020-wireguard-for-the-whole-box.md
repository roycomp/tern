# ADR-0020: WireGuard for the whole box

2026-12-21. The user: a WireGuard config added from the UI and over SSH; once given it is enabled and
connects by itself, at every boot; every connection between the box and the internet goes through it.

## Decision

Tern's own package `packages/tern/tern-wireguard` (a Python program as root, its units), not ConnMan's
WireGuard: ConnMan has its own file format, needs a unit per connection, and leaves the internet open
while the tunnel is down.

1. **One standard config** (`wg-quick`'s format, as providers hand out), kept at
   `/storage/.config/tern-wireguard.conf` (0600). Given by the phone's setup page, by
   `tern-wireguard import`, or by copying a file to that path (watched). A new config is enabled and
   connected at once. Off keeps it; remove deletes it.
2. **Fail closed.** While enabled, nothing reaches the internet outside the tunnel, also before it is
   up, while it is down, and at boot (the guard is up before ConnMan). Two layers: policy routing
   (main's default route suppressed, the tunnel's table, then unreachable) and an nftables output
   chain, which also holds sockets bound to a device (ConnMan's own). IPv6 the same, blocked when the
   config has none.
3. **The local network stays direct**: directly connected subnets, DHCP, multicast. SSH, shares,
   Radarr, Sonarr and the setup page work with the tunnel up, down or misconfigured, so the box can't
   be locked out of. Other private networks go through the tunnel.
4. **Outside the tunnel**: WireGuard's own packets, and the lookup of the endpoint's name (this
   program's socket only, by its mark). Nothing else.
5. **DNS**: the config's servers, through the tunnel; without any, 1.1.1.1 and 9.9.9.9 through it,
   never the router's (which would ask the internet outside it).
6. **The clock**: a server refuses a handshake older than the last it saw, and a box that lost power
   can start weeks behind, with NTP behind the tunnel. So the last handshake's time is kept, and the
   clock is moved up to just past it before connecting; NTP through the tunnel then sets it (a step
   of more than a minute only when two servers agree).
7. **Nothing new comes in from the tunnel**: only answers (SSH may have the image's password).
8. **Config lines that run commands** (`PostUp` and the like) are never run: they are ignored and
   named in the status. A config that doesn't take all IPv4 traffic (`AllowedIPs`) is refused.
9. **The time zone** isn't looked up while enabled (it would be the exit's country): the last one, or
   the user's choice, stays.
10. Keys are never logged, shown, or given back by the status, the page or the UI.

## The helper's interface

`/usr/bin/tern-wireguard`, like `tern-ssh`: no shell, exit 0 done, 1 failed, 2 usage, 3 refused.
`tern-shell` runs it with few capabilities (no `CAP_NET_ADMIN`): the verbs only write files and ask
systemd; the service does the network's part and writes `/run/tern-wireguard/status`.

- `import -|FILE`: checks, keeps, enables, connects. Refused: exit 3, nothing changed, and
  `tern-wireguard: refused: <reason>` on the error output, `<reason>` one of `too-big`,
  `not-a-config`, `bad-private-key`, `bad-address`, `no-peer`, `many-peers`, `bad-public-key`,
  `bad-preshared-key`, `bad-endpoint`, `not-all-traffic`, `bad-value`.
- `on`, `off`, `remove`.
- `status`: lines `key=value`: `config=none|ok|invalid`, `reason=<as above>` when invalid,
  `enabled=yes|no`, `state=off|connecting|connected|failed`,
  `problem=no-network|endpoint-lookup|no-handshake|internal` when not connected and known,
  `endpoint=host:port`, `handshake=<seconds since the last>`, `ignored=PostUp,...`.
