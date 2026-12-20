# Behaviour worth knowing

Details an operator or a maintainer needs, kept out of the README so it stays
usable as a quick start.

## DHCP renewal

At half the lease time (T1) the server sends a renewal REQUEST carrying the
address it holds in `ciaddr`, a freshly computed Option 60 authenticator, and
the granting server as destination. It does not send options 50 or 54, because
those belong to a full acquisition.

This matters: measured on the live network, a DISCOVER at T1 was answered with a
**different** address, while the renewing REQUEST kept the original binding. A
captured set-top box renews the same way, except that it also unicasts at layer
two — which would need the server's MAC, so our frame stays broadcast there.

A refused renewal (`NAK`) falls back to a full DISCOVER/REQUEST exchange.
Timeouts and I/O errors are retried until expiry instead, because the held lease
is still valid and a DISCOVER could move the address. If the lease expires, or
the provider assigns a different address, the process exits with status 1 so the
supervisor restarts it on the new lease.

## Routing isolation

The leased address is added without a prefix route. Its subnet and a default
route via the lease's router go into one routing table, reachable only by
traffic from the leased address (`ip rule` at the same priority, ahead of
`main`). Both numbers come from `--route-table` (default 4788, "IPTV" on a
keypad; valid range 1–32765 so the rule stays ahead of `main`).

**Pick an unused table.** Startup replaces the routes for the leased subnet and
default in that table, and deletes every existing rule that selects it, so a
table another service already uses loses its routes and rules. Check
`ip route show table 4788` before the first start and move aside with
`--route-table` if it is taken.

The EPG and HLS clients bind to that address and the interface, so they reach
the provider whatever the host's own routes or overlapping subnets are, and the
host's other traffic never enters the IPTV network. No provider subnets are
assumed or hardcoded.

Cleanup differs by mode. Under netifd, `ifdown iptv` removes the address, its
routes and the rule. Standalone, stopping the process (SIGTERM, Ctrl-C, or a
crash) leaves the address and rule in place — they are removed only when a
renewal fails or the provider hands out a different address, which exits with
status 1. A restart reuses the table and replaces its routes, so nothing
accumulates, but the address stays on the interface after a plain stop.

## One subscription, one session

The provider binds the EPG account to the set-top-box MAC, one session each.
Measured 2026-11-09: two instances on distinct DHCP MACs but a shared
`--epg-mac` both got leases and both authenticated, but only the **most recent**
login could fetch a live playlist. The displaced one returned

```
503 epg-tvod: EPG response could not be parsed: hls address: expected value at line 35 column 1
```

and did not recover until restarted — while its cached M3U and XMLTV kept
answering 200, because the guide lives in memory. That combination is easy to
misread as a network fault. Run one instance per subscription; concurrency needs
a second subscription with its own MAC.

## Guide refresh and provider throttling

The provider answers a large share of concurrent programme-window requests with
HTTP 503. The server retries the failed windows with lower concurrency and
backoff. Windows that still fail keep the previous snapshot's programmes, so a
refresh never wipes the guide. It is not an all-or-nothing operation: the refresh
succeeds when at least one window answered, and the failed count is logged, so a
successful `POST /metadata/sync` or a completed refresh does not mean every
window was fetched. Only a cycle where nothing succeeded is an error.

## Playback HEAD probes

`HEAD /stream/{channel}.m3u8`, `/replay/{channel}/{programme}.m3u8`,
`/stream/{channel}.m3u8?utc=...` and `/catchup/{channel}.m3u8?utc=...`
validate the same local channel, programme and start-time inputs as GET, then
return 200 with an HLS Content-Type and an empty body. They do not obtain
provider playback URLs, fetch or rewrite playlists, or register tokens.

`HEAD /_hls/{token}` requires an existing, unexpired token and returns an empty
body without fetching upstream or extending the token or replay session lifetime.
Its Content-Type is inferred from the stored URL path: HLS for `.m3u8`,
`video/mp2t` for `.ts`, and `application/octet-stream` otherwise. Unknown or
expired tokens and invalid playback inputs retain their usual error responses.
A successful HEAD confirms local validity, not provider availability.

## Catch-up start time

Catch-up requests use `utc` (or the `start` alias) as the requested playback
start, including positions inside a programme. The guide selects the programme
covering that instant. The provider returns the complete programme even when
given an interior start time, so the server requests the complete programme and
applies the relative offset to its media playlists. `/stream/...?utc=...` uses
the same path. Programme-ID replay URLs play from the original start.

Segments before the requested position are omitted. A standard `EXT-X-START`
hint carries the remaining offset inside the first segment; players that ignore
it start at that segment's beginning (at most one segment early).
Seeking supports completed media playlists and growing programme playlists
whose beginning remains available. Growing playlists retain the absence of
`EXT-X-ENDLIST`, so players can refresh them as segments arrive; refreshes apply
the same programme-relative offset and preserve segment sequence and decoding
context. The requested position must fall within the currently listed segments.
Sliding windows that remove the programme's beginning cannot preserve this
relative timeline. Unsupported or malformed seek timelines fail instead of
silently restarting the programme.
The supported seek profile includes identity AES-128 segments, clear init maps,
byte ranges and discontinuities. Delta/low-latency playlists, encrypted init
maps and non-identity encryption are rejected for nonzero seek offsets.

## Replay resource lifetime

Each replay or catch-up request opens a playback session. Its master and media
playlists, segments, initialization maps and encryption keys share a five-minute
idle deadline: accessing any of them extends the deadline for the whole session,
including resources that the player has not requested yet. A player can therefore
consume a long replay without reloading its complete `EXT-X-ENDLIST` playlist
every five minutes. Separate replay requests remain independent even when their
upstream URLs match.

After five minutes without a resource request the session expires. Resuming after
a longer pause requires opening the replay again to obtain fresh proxy links.
Live playlists keep their existing per-resource idle expiry and URL reuse.
The in-memory store remains bounded to 10,000 distinct resources. Registration
reclaims expired sessions and resources, then evicts the oldest eligible live
resources if needed, then evicts whole replay sessions in least-recently-used
order. Accessing any resource refreshes its session's position in that order.
The replay session being extended is protected from eviction. If its existing
resources and the new resources cannot fit together, registration fails without
evicting other published resources. Evicted sessions require opening the replay
again to obtain fresh proxy links.

## Logo directory

The provider's channel data carries no logos (`ChannelLogURL` is always empty),
so logos are the operator's to supply: a channel's logo is
`<logo-dir>/<channel-id>.png` (`--logo-dir`). Channels with such a file get a
`tvg-logo`/`icon` pointing at `/logos/<channel-id>`; the rest get none. Files are
checked on each feed render, so a logo added later appears after the next
refresh.
# Runtime status

`GET /status` exposes only operational counts and refresh timestamps. `/healthz`
keeps its existing semantics. Token entries and replay sessions exclude expired
items, capacity is 10000, and capacity failures accumulate per rejected
registration (including oversized batches).

Guide `last_attempt_at` records provider refresh attempts; `last_success_at`
updates only when at least one programme window is fetched successfully. Both
are UTC timestamps or null. Loading cached programmes does not mark them fresh
and triggers the existing immediate background refresh. `failed_windows` counts
the latest refresh's final failed windows, including total failure; a retry that
succeeds does not count. `last_error` is null on recovery or a fixed redacted
category (`provider_refresh_failed` or `programme_windows_failed`). `channels`
and `programmes` describe the current snapshot, retained when refresh fails.
While a refresh is in flight, the last completed `failed_windows` value remains
visible until the new attempt has a final result.

Playback `in_flight` counts upstream media response bodies until EOF, read error,
or drop, excluding playlists and HEAD. It does not count viewers.
`upstream_failures` accumulates playback URL lookup, send, non-2xx status,
playlist read, and media chunk errors. Token expiry and local rewrite/seek errors
are excluded. Counters reset on restart. Status never includes upstream URLs,
token values, credentials, or programme text.
