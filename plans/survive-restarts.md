# A restart that nobody notices

## Goal

When the server is gone for a few seconds, whatever was playing goes on by itself. The update still waits until nobody is watching ([`restart-when-quiet.md`](restart-when-quiet.md)) until this has been tried on a real TV.

## Decisions

Asked for by the user, 2026-12-27:

1. **The page's player reconnects by itself**, for up to a minute, and goes on from the same place at the same speed. One that was paused stays paused. After three tries at the same place it says what is wrong, as before.
2. **A film that is passed on from another server waits for that server**, for up to a minute, on the same connection to the TV. It asks for the rest with `Range` and `If-Range`, and gives up when the answer isn't exactly that part of the same file.
3. **No goodbye to TVs before a restart.** The server knows of a restart for its own update. A script says so by asking `apitorrentd ready-to-restart`: a stop within two minutes of a yes is that restart.
4. **A script that replaces the program** does everything else first, so that only the restart itself interrupts.
5. **The listening sockets stay open**, so that who connects waits and isn't refused.

- **systemd's file descriptor store, not a socket unit.** With a socket unit, a connection starts the service, also while a script has it stopped to make a backup, and its addresses would have to be configured twice. The store holds whatever the server listens on. systemd empties it when the service is stopped for good.
- `rustix` sends the messages to systemd, and `listenfd` takes the sockets over: the workspace has no `unsafe` code.
- Two versions side by side: still not wanted.

## Steps

- [x] The page's player
- [x] Films passed on
- [x] Goodbyes
- [x] The daemon hands its sockets to systemd and takes them back
- [x] `FileDescriptorStoreMax=` and `NotifyAccess=main` in both units (`packaging/linux`)
- [ ] Try it on a real TV

## Findings

2026-12-27, on the build host:

- **Sockets kept by systemd** (a user unit with `NotifyAccess=main` and `FileDescriptorStoreMax=64`, one request every 0.1 s, 60 in all): none was refused during `systemctl restart` (longest wait 3.8 s) or after `SIGKILL` with `RestartSec=3` (3.4 s). After `systemctl stop` connections are refused, as they should be.
- **The page's player** in headless Chromium, with the server gone for 22 s. Connected directly, Chromium asks again by itself, and the film went on when the server was back. Behind a proxy that answers 502 it gives up at once; there the page said "Reconnecting…" and went on 0.6 s after the server was back, at the same place and speed. A paused film stayed paused both times, and played on when asked.

## Things not to do

- Don't keep a socket at systemd that the server closed: who connects would wait for good.
