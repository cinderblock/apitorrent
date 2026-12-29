# Transfers between servers that adapt to the connection

Follows [`media-cache.md`](media-cache.md) and [`save-queue.md`](save-queue.md).

## Goal

Asked 2026-12-25:

1. Move large files over several connections, with more or fewer of them as conditions change, for the copies of films a server at home keeps, and for the desktop app's downloads.
2. A second route over UDP, for connections that lose packets. Later a third, through a relay near home. The transfer uses what measures faster.
3. Write to the final file name by default, so that a file can be watched while it downloads. A temporary name is a setting. The same for downloads from links.
4. In the TV library: the same file only once, with other versions still there to choose, and folders for what was added recently and for years.

## Why

One connection over 160 ms of distance and about 8% of segments sent again brought 60 to 143 Mbit/s, and as little as 23 at times. Eight brought 556 to 810 (2026-12-25). TCP takes each lost packet for a full line and slows down, so one connection never gets far; many share the loss.

## Decisions

- **One engine, `crates/apitorrent-transfer`**, for both. It knows no HTTP and no files: a `Source` opens a part, a `Target` says which part is needed next and takes the bytes. A route is a kind of `Source`.
- **How many connections** (`Lanes`): begin with 4, and go up by half or more while the total grows by at least a quarter of what the new ones would bring if each were as fast as the others. Else go back, wait, and try again later, with more or with fewer in turn. A sudden change of speed is looked at right away. Refusals (429, 503) lower it. Lost connections don't: after an outage it would crawl on one connection for minutes. At most 12, since a server gives one user 16.
- **Who gets what** (`Board`): parts from the start of what is needed, each about 4 seconds long at the present speed, so that the front of the file moves on steadily. A connection that finishes takes the next part over the same connection. At the end, or when a player waits for a slow one, part of what the slow one has left goes to another.
- **A player that jumps comes first**: the connection furthest from any player makes way.
- **The end of a file comes early** in the desktop app, after the first part: many films have their index there.
- Zips come over one connection: the server has to read everything before the place where a part begins.
- Downloads from links keep one connection: those servers belong to other people. Where they are until complete is the setting for unfinished files that torrents have (`Settings.unfinished`), not one more.
- A file that would replace another one in the desktop app always gets a temporary name: the old one stays until the new one is whole.
- **Library**: the same file is one of the same title, version, size, and ending. Anything else stays, with its version in the title. "Movies by Year" is there if any film has a year. "Recently Added" has 50 entries, and shows a season once when several of its episodes came within a day.
- **Several ways to one server** (`Routes`, `Ways`): a server entry can have more addresses than its own. Now and then all connections go another way for a few seconds, and what they bring together is compared (since 2026-12-27; before, one connection next to the others was, which said little on an uneven line and nothing about UDP). They all take the way that is clearly faster, not both: they share the last stretch home, and the server counts them all.
  - Another address has to be a quarter faster to be taken. The server's own is taken again once it is about as fast, since a relay costs someone traffic. Measured again after one minute, then less and less often up to ten, or 30 seconds after the usual way got much slower. It has to beat the best of the last three measurements of the usual way.
  - Each way is compared with as many connections as it did best with, or with 12 while that isn't known. Only at the very start, when nothing is known, all ways are compared right away with the 4 a transfer begins with, and again half a minute later.
  - What was learned belongs to the server, not to the film.
  - When an answer is three seconds late, another way is asked too, and the first answer counts. A way that failed rests for 30 seconds, then longer.
  - Only the server's own address speaks for it. A 404 or 401 from a relay means that the relay doesn't work, not that a film is gone. Otherwise a relay with a wrong setting would delete the copies.
  - Added and removed at an existing entry (`PATCH /media/servers/{id}`): removing the entry would delete its copies. A new address is asked first.
- **UDP** (`crates/apitorrent-quic`, decided 2026-12-27): QUIC with `noq`, because its pacer takes a rate, and a congestion control of our own (`Pace`). Each piece of 256 KiB has a stream of its own.
  - The server that has the files turns it on (`Settings.media.udp`, off by default, port 8744). `GET /media/shared/udp` gives the port and the key's hash over HTTPS. The client accepts that key and no other. So a relay only forwards packets, and there is no second certificate to look after.
  - A request goes through the HTTP router of the server, with the token, so there is one place that says who gets what.
  - Every address is tried both ways, so with a relay there are four.
- Unfinished files in the final place have their full length from the start, and are sparse. A player that catches up with the download sees zeros there, and may stop or glitch.

## Steps

- [x] `apitorrent-transfer`: lanes, board, driver, with tests
- [x] Media cache on it
- [x] Desktop save queue on it, final name by default, setting for a temporary name
- [x] Downloads from links: final name by default, the setting for unfinished files otherwise
- [x] Translations, README, architecture, Gemini review
- [x] Library: same file once, Recently Added, Movies by Year
- [x] On `master` since 2026-12-26 (`3dc6590a`), with CI run on every system
- [x] In a release, for the always-on server at home: 0.6.3, 2026-12-26
- [x] UDP route (QUIC, a sender that doesn't slow down for each lost packet), TCP when UDP doesn't get through: built and tested on loopback, 2026-12-27
- [x] UDP on the real line: the port open on the seedbox (since 2026-12-28 2:09 AM PST; it answers from home, from the relay, and from the build host, over IPv4 and IPv6) and at the relay (forwarded since 2026-12-28 9:58 AM PST, IPv4 only; a QUIC packet from home gets its answer through it), a release at home (0.6.5, since 2026-12-28 2:22 PM PST), and all four ways measured there while nothing else played: UDP straight from the seedbox is the fastest (see the findings)
- [ ] The same in the evening, when the line loses packets. Not measured yet: at 8:02 PM PST on 2026-12-28 somebody was watching, and at 12:30 AM the line was good again
- [x] Relay near home, 2026-12-26: passes on the shared media and nothing else
- [x] Choosing between addresses by measuring, 2026-12-27. Only measured in tests so far, not yet on a line that is really bad
- [x] In a release: 0.6.4, 2026-12-27
- [x] On the server at home, with the relay's address added there, 2026-12-27
- [x] Fewer changes back and forth between two addresses on an uneven line (see the findings of 2026-12-27): 4 changes in 11 minutes on a made-up uneven line, against one about every 20 seconds before. Not seen on the real line yet

## Findings in use

- **Two addresses on the real line, with 0.6.4** (2026-12-27, 2:13 to 2:16 PM PST, two films of about 4.8 GB, one after the other, each while a player read 17 Mbit/s; playback never waited):
  - The line was uneven. One connection straight to the seedbox brought 8 to 25 Mbit/s in the first seconds, against 125 to 133 the night before. One connection through the relay, 40 seconds later, brought about 119, while each straight one had about 45.
  - First film: the relay was taken after 5 seconds, and then the address changed four more times in 80 seconds, about every 20 seconds. The line went between 170 and 920 Mbit/s.
  - Second film: up to 900 Mbit/s straight, and no change at all, not even when the relay's one connection was the faster one.
  - So the relay can help on an uneven line, but the choice is made from too little: it changes too easily in one case and not at all in the other. Not known yet: whether the changes cost speed. To find out: the same film with one address, with the other, and with both, in turns, while nothing plays.

- The server at home with 0.6.3, 2026-12-26 7:37 PM PST, one film of 5.4 GB while a player read 17 Mbit/s of it: the first bytes came after 0.7 s. The copy went from one connection to 12 in 35 seconds, and the line from 42 to between 500 and 650 Mbit/s. One connection had brought 86 to 138 Mbit/s the night before.

- **The relay is no faster while the line is good** (2026-12-26 11:20 PM PST, nobody watching). In Mbit/s with 1, 4, and 12 connections: from the seedbox to home 125 to 133, 443 to 493, 825 to 842; from the seedbox to the relay 130 to 137, 387 to 459, 932. Both have the ocean in between (165 and 172 ms), and the relay is 14 ms from home. About 0.5% was sent again. So the relay can only help when the direct way is bad and the relay's isn't, and that hasn't been measured yet.

- **A transfer could end as finished with parts missing** (found by a test, 2026-12-27; in 0.6.3 and 0.6.4 too): one connection broke off, and all others came to their end during the pause before it was tried again. Fixed in `run`. The media cache looks at what is missing and goes on by itself. The desktop app doesn't: a download there could be shown as finished with zeros in it. So the fix belongs in a release soon.

## Findings for the UDP route

- **UDP straight from the seedbox fills the line at home** (0.6.5, 2026-12-28 3:05 to 3:15 PM PST, two films of 4.7 and 4.9 GB, a minute each, while a player read 17 Mbit/s of them; the line was good). Averages at the network card, once a way was up to speed:
  - Straight, UDP: 880 to 930 Mbit/s, most seconds about 950, which is all a gigabit port does.
  - Straight, HTTPS: about 470 Mbit/s with 4 connections, about 680 with 12.
  - Through the relay, HTTPS: about 155 Mbit/s, very even, for 15 seconds. How many connections it had wasn't recorded.
  - Through the relay, UDP: 240 to 700 Mbit/s, still going up when its 4 seconds were over.
  - The first film took UDP after 17 seconds. The second began with it, tried HTTPS with 12 connections after 30 seconds, and went back. The player got its first bytes after 0.5 to 0.6 s and never waited.
  - Each try of another way costs 10 to 20 seconds at a lower speed. With a film of 5 GB that is noticeable in the copy, not in what is played.
  - Before the relay's UDP there were about 3 seconds with next to no data. Probably its IPv6 address, which is tried first and doesn't pass UDP on. Not proven.
- **After midnight, straight HTTPS was as fast as UDP** (0.6.5, 2026-12-29 12:30 AM PST, one film of 5.2 GB, a minute; the line was good, so this says nothing about a bad one). Averages at the network card:
  - Straight, UDP: about 910 Mbit/s over 20 seconds. Straight, HTTPS with 12 connections: about 935 over 15 seconds, against 680 in the afternoon. The copy changed from UDP to HTTPS after 28 seconds.
  - Then it tried the relay over HTTPS, which brought about 165 Mbit/s. For about 14 seconds the whole copy went at 150 to 570 Mbit/s instead of 900. The film was complete about 66 seconds after its copy began.
  - The start was slower than in the afternoon: first bytes after 2.8 s instead of 0.5 to 0.6, and about 6 seconds until the line was in use. After that the player never waited longer than 0.2 s. Seen once, cause not known.
  - The system dropped no UDP packet for lack of room.
- **208 KiB is enough for the UDP socket at home.** At 950 Mbit/s the system dropped no packet for lack of room (`RcvbufErrors` stayed 0 in both runs), so `net.core.rmem_max` stays as it is.

- Linux gives a UDP socket at most `net.core.rmem_max` (208 KiB by default, 2 ms at 800 Mbit/s).
- **A sender that is woken late took that for a slow line, on every system (fixed 2026-12-27).** `noq`'s pacer lets at most 2 ms worth of packets go out at once and doesn't catch up. `Pace` goes by what arrives, so each late wake-up lowered the speed a little more. On the made-up line, wake-ups 4 ms apart left 23% of the speed; over UDP on Windows a film came at 280 kB/s on one machine, and CI showed it as "the UDP connection was lost: connection lost" and as a film that came over TCP. Now a round in which less was sent than allowed doesn't count (`HELD_UP`), unless the window was full, packets wait, or more get lost, and the library is told a higher speed until the right one comes out (`hurry`). 96% on the made-up line, and 80 of 80 runs of the film test on Windows, half of them without the 1 ms timers (`timer.rs`), which still help above 20 MB/s.
- **More rules for choosing a way weren't worth it.** Tried on 2026-12-27: comparing with the best of a minute instead of 12 seconds, forgetting old speeds only once a way stays slow, up to three measurements of the other way, and trying again soon when it was unclear. On random uneven lines all of them were 2 to 3% faster at best, and some were worse. A line that repeats every 55 seconds had made them look much better, so measure on random ones.

- QUIC already does "send the pieces, and hear which ones are missing": every packet has a number, lost ones are sent again in new packets, and streams don't wait for each other. What decides the speed is the congestion control.
- `quinn-proto` 0.11.19 has a BBR after version 1, marked "Experimental! Use at your own risk", and its pacer goes by the window, not by a rate.
- `noq` 1.7.0 (a maintained fork of quinn by n0, Rust 1.89, rustls) has BBR version 3 and a pacer that takes a rate. Version 3 backs off above 2% loss (`LossThresh`), so at 8% it would slow down too. The controller is a trait in both, so one that puts up with more loss can be our own.
- **One stream can't carry a whole film.** With many packets missing, both libraries end the connection: "too many gaps in stream buffer" (1,024 pieces per stream, `MAX_CHUNKS`). So each piece of 256 KiB or so gets a stream of its own, and the receiver puts them together. That is the "scattershot" that was asked for.
- First comparison (2026-12-25), on a made-up line of 200 Mbit/s, 80 ms each way, with a queue of 80 ms; Mbit/s after the first four seconds, on a busy machine, one run each, so only the large differences mean something:

  | Random loss | cubic | BBR 3 (`noq`) | BBR 1 (`quinn`) | our own trial |
  | --- | --- | --- | --- | --- |
  | 0% | 67 | 192 | 222, but the queue drops 53% of what it sends | 205 |
  | 1% | 0 | 67 | 193, drops 45% | 173 |
  | 8% | 0 | 0 | 138, drops 38% | 67, drops nothing |

  BBR 1 is fast by flooding the line, which hurts everything else on it. The trial goes by what arrives, by its own share of loss, and by the waiting time it causes. It is about 100 lines.
- **The real line, at 1:40 AM PST on 2026-12-26 (nobody watching), loses next to nothing.** Numbered UDP packets at an even pace, five seconds each: 100, 300, and 600 Mbit/s arrived whole, and 850 Mbit/s lost 0.02%, with no extra delay. TCP sent 0.01% again, paced or not. So the 8% of the evening before comes and goes with the time of day, and the comparison above with random loss says little about this line.
- **What holds one TCP connection to about 138 Mbit/s is the sender's buffer**, not loss: Linux lets it grow to 4 MB (`net.ipv4.tcp_wmem`), of which about 2.8 MB are in flight, once every 165 ms. Four connections brought 510, eight brought up to 810. Several connections solve this without touching the server.
- **Still open: how UDP does while the line is bad.** Measure both again in the evening, when nothing plays: UDP at an even pace, and TCP, one after the other. If evenly paced UDP loses as much then, only sending more than what gets lost helps, and it gets there no faster than TCP over enough connections.
- With equal priority all streams finish at once, at the end. Pieces need an order (`priority`, or no fairness between streams), so that the start of the file comes first.

## Not to do

- No speed tests while something plays.
- Don't raise the number of connections past what the server allows one user.
