# MKV films as MP4, for players that don't take MKV

The user asked for it (2026-12-29): "Can you add support for reencapsulating in MP4 so that we have better support on more players? Avoid re-encoding", and "Ideally this should happen all on the DLNAd".

## Goal

`apitorrent-dlnad` offers each MKV film as an MP4 too. The video and the sound are the same bytes in another container: nothing is decoded or encoded.

## Decisions

- **All of it is in `apitorrent-dlnad`.** The server that has the film needs no update, and does no work for it.
- **Beside the original, not in its place.** DLNA lets an item have several resources, and a player takes one it can play. The MKV is first by default, so players that are fine with it notice nothing. It has more in it: every sound track, embedded subtitles, and chapters. Setting: `[tv] mp4 = "also" | "first" | "off"`. `first` is for players that only look at the first resource.
- **Settings for single players** (the user, 2026-12-30: "maybe the DLNA server can have options that serve known codecs to certain known clients?", and "yes, build the per-player mp4 setting"). `players` under `tv`, only in the config file: each entry names a player by its address, a part of its `User-Agent`, or both, and has its own `mp4`. The first that fits counts. The player that browses decides, which is the phone if an app plays films on a TV; so the MP4 itself is there for all players as soon as one is offered it.
- **No ffmpeg.** The program stays one file. The converter is a crate of its own, `apitorrent-remux`, without I/O and without `unsafe`.
- **The MP4 is never written to the disk.** It is laid out before anything is sent, so its size is known and players can skip to any byte (`DLNA.ORG_OP=01`), as in a file. Any part of it can be made from the part of the MKV it comes from.
- **It is a fragmented MP4.** An ordinary one starts with a table of every frame's size, and in an MKV those are spread over the whole file, so the whole film would have to be here before it starts. A fragmented one has a small table every few seconds.
- What can't be in it is left out: embedded subtitles, attachments, and sound in formats MP4 players don't know (TrueHD, PCM, Vorbis). A film whose only sound is one of those isn't offered as MP4. Neither is one without an index (`Cues`), or with other video than H.264, HEVC, and AV1.

## How it is laid out

`ftyp`, `moov`, `sidx`, then one *slot* for each entry of the MKV's index (`Cues`), then `mfra`. The index says where each slot's part of the MKV starts and ends, so a slot gets that many bytes and a little more for the tables. What is left of it is filled with a `free` box. A slot is one fragment (more only above 48 MiB), with sound and video alternating every half second in it.

- MKV has only the time at which a frame is shown. The time at which it is decoded is made from that: the same times in order.
- Everything is four frames later than in the MKV, so that no frame is shown before it is decoded.

## Steps

- [x] `apitorrent-remux`, with tests and a fuzz target
- [x] `apitorrent-tv` and `apitorrent-dlnad`: the second resource, the setting, copies and no copies, and a log line for each player and format
- [x] Files from ffmpeg and mkvmerge: the MP4 has the same packets as the MKV; ffmpeg, mpv, VLC, and GStreamer play it
- [x] README, `--example`, Gemini's review
- [x] Settings for single players (2026-12-30)
- [ ] The set-top box that didn't open MKV films. It is in someone else's network, and it isn't known yet whether the MP4 helped.

## Findings (2026-12-29)

- **Several fragments in a slot break skipping in ffmpeg.** It starts at the fragment nearest to the time, and one without a key frame at its start gives `Could not find ref with POC …`. So a slot is one fragment.
- **VLC wants fragment numbers without gaps** (`Fragment sequence discontinuity detected 4097 != 2`). They count up by one now.
- **GStreamer can't skip in a fragmented MP4 over HTTP**, also not in one that ffmpeg made: `ignoring seek in push mode in current state`. From the disk it can. It plays from start to end. Many TVs and boxes are built on GStreamer, so this may matter.

## Open questions

- An ordinary MP4, for players that don't take fragmented ones or can't skip in them? It needs the place and size of every frame before it starts. Either the server that has the film lists them (a few MB for a film; it reads its whole file once), or `apitorrent-dlnad` waits until the whole film is kept here. Recommended: the first, and only if the set-top box turns out to need it.
- The same for films that a full apitorrent shares with TVs itself? `apitorrent-tv` could do it; it needs a setting in the web UI. Recommended: after a real TV has shown that it helps.
- Embedded text subtitles in the MP4? Recommended: later.

## Things not to do

- No entries for known players that come with the program, before someone has seen what that player needs. No guesses.
- No re-encoding, also not of sound.
