# WireGuard for the whole box

The decision is [ADR-0020](../decisions/0020-wireguard-for-the-whole-box.md); the program is
`packages/tern/tern-wireguard` (its docstring has how it is done). Without a config nothing of it
runs and the box's network is as before.

## Adding a config

A provider's or your own server's config in `wg-quick`'s format, one `[Interface]` and one
`[Peer]`. Placeholder keys and documentation addresses only:

```
[Interface]
PrivateKey = <your private key, 44 characters ending in =>
Address = 192.0.2.2/32, 2001:db8::2/128
DNS = 192.0.2.1

[Peer]
PublicKey = <the server's public key>
PresharedKey = <only if the server gave one>
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = vpn.example.com:51820
```

It can be added from Settings (Network, WireGuard: "Add a config from your phone or computer"
shows a code and an address for the setup page), from the setup wizard's phone page, or over SSH.
It is switched on and connected at once, and again at every boot. After `off`, a different config
given by any of these ways switches WireGuard on again, and from then on it stays on.

```
ssh root@box tern-wireguard import - < wg.conf      # checked before it is kept
scp wg.conf root@box:/storage/.config/tern-wireguard.conf   # picked up by itself
ssh root@box tern-wireguard status
ssh root@box tern-wireguard off       # the config is kept
ssh root@box tern-wireguard on
ssh root@box tern-wireguard remove    # deletes it
```

`import` refuses a config with `tern-wireguard: refused: <reason>` and exit code 3, changing
nothing: `too-big` (over 16 KB), `not-a-config`, `bad-private-key`, `bad-address` (an IPv4
`Address` is needed), `no-peer`, `many-peers`, `bad-public-key`, `bad-preshared-key`,
`bad-endpoint`, `not-all-traffic` (`AllowedIPs` must take all of IPv4: `0.0.0.0/0`, or its two
halves), `bad-value` (an unknown line among them). A file copied by `scp` isn't checked before:
`status` then says `config=invalid` and why, a tunnel already running stays, and the box stays
closed. `PostUp`, `PreUp`, `PostDown`, `PreDown`, `SaveConfig`, `Table` and `FwMark` are never
run or used; `status` names them (`ignored=`).

`status`:

| line | values |
|---|---|
| `config` | `none`, `ok`, `invalid` (with `reason=`) |
| `enabled` | `yes`, `no` |
| `state` | `off`, `connecting`, `connected`, `failed` (not connected for 30 s; it goes on trying) |
| `problem` | `no-network`, `endpoint-lookup`, `no-handshake`, `internal` |
| `endpoint` | `host:port` |
| `handshake` | seconds since the last one |

A server that stops answering is noticed by `status` only when the last handshake is about three
minutes old; nothing gets out in the meantime either way. The service's log:
`journalctl -u tern-wireguard`. Keys are in neither.

## What goes where while it is on

- **Through the tunnel:** everything between the box and the internet, IPv4 and IPv6, and also
  private networks the box isn't directly on (another VLAN or subnet behind the router).
- **Direct:** the subnets the box is directly connected to (SSH, shares, Radarr, Sonarr, the
  setup page), DHCP and multicast (mDNS). These work with the tunnel up, down or misconfigured.
  The box takes its subnets from what the network tells it (DHCP, router advertisements): a
  hostile network can claim a large part of the internet (up to a `/8`) as its own, and that
  part would go direct.
- **The tunnel's addresses** are set as single hosts (`/32`, `/128`) whatever prefix the config
  writes, so a config can't take the local network into the tunnel.
- **Outside the tunnel, to the internet:** WireGuard's own packets and the lookup of the
  endpoint's name. Nothing else, also at boot and while the tunnel is down.
- **IPv6** goes into the tunnel when the config has an IPv6 `Address`, and is closed otherwise.
- **Nothing new comes in from the tunnel**, only answers (and ping). Port forwards on your
  router to the box don't work either, and neither does SSH from another subnet: its answers go
  into the tunnel.
- **DNS:** the config's `DNS` servers, through the tunnel; without any, `1.1.1.1` and `9.9.9.9`
  through it. No DNS query goes to the local network, the router included.
- **The time:** the box asks NTP (`pool.ntp.org`) through the tunnel, and moves the clock by
  more than a minute only when two servers agree. A clock far behind (no power for weeks) is
  first moved up to the last handshake's time, or the server would refuse.
- **The time zone** is not looked up (it would be the server's country): the last one stays, or
  write yours to `/storage/.config/tern-timezone`.

ConnMan's check for internet access can't get out, so it logs a warning every few minutes and
calls the connection `ready` rather than `online`. Nothing on the box depends on that.

## Names on your own network

Names that only your router's DNS knows (a NAS as `nas` or `nas.lan`) don't resolve while
WireGuard is on, because nothing asks the router. Use instead:

- the address, `192.0.2.10` (give the machine a fixed one in the router);
- its `.local` name, if it announces one by mDNS (NAS systems mostly do): the image resolves
  those (`avahi` and `nss-mdns`, on by default, and multicast stays on the local network;
  not yet tried against another machine on a box with the tunnel up);
- a line in `/storage/.config/hosts.conf`, read at boot, so reboot after editing it:

  ```
  192.0.2.10 nas nas.lan
  ```

## Testing

```
python3 -I -B packages/tern/tern-wireguard/tests/test_tern_wireguard.py   # no privileges
packages/tern/tern-wireguard/tests/e2e/run.sh                             # rootless podman
```

The second runs the program, installed as the package does it, between network namespaces in a
container with no network of its own: a box, a router that watches every packet the box sends,
and a WireGuard server with an internet behind it. systemd and ConnMan are stood in for, so the
units' ordering and ConnMan itself are only seen on a real box. The checks are in groups, run
side by side in a container each (about a minute and a half); `run.sh files quiet` runs some.
