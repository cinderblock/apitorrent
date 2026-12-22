# Import from another machine

## Goal

Step 3 of "Approved by the user" in `plans/client-imports.md`: move everything from a client
running on another machine, such as from one seedbox to another. Copy its state and its data
directly between the machines, resumable, with a disk space check first. Then check the pieces,
stop each torrent there, and start it here.

The bar: nothing lost, nothing downloaded again, nothing started that was stopped.

**Status: built 2026-12-20. All steps are done.**

## Environment

- Branch `import-remote-machine`, in its own worktree. Rust and web checks run on the build host
  (`rbuild`), with `CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0`.
- Tried only against throwaway containers on the build host: an OpenSSH server beside each real client.
  The user's servers and seedboxes are off-limits without a yes for each change.

## Decisions already made (by the user)

1. Data is copied directly between the machines. It is fetched over BitTorrent only when the user
   chooses that.
2. Resumable, with a disk space check first; pieces checked before anything stops there.
3. It extends the one-click cards, the wizard, and the take-over. No new page.
4. That torrents move one by one, each as soon as it is ready, has to be clear to users
   (2026-12-20). See "What the user sees".
5. "yes, build it with SSH, one torrent at a time serially" (2026-12-20). SSH is the only backend
   for now. The next torrent starts copying only after the one before it has switched, or failed.
   Within one torrent, several requests may be in flight.

## What people have

Read 2026-12-20 from the providers' own pages. The rest of each provider's docs weren't read.

- **Whatbox**: an SSH shell; login by password, or by key once one is added. Port forwarding is
  documented, both for browsing and for reaching the slot's Deluge daemon. Its own guide for
  changing slots is `rsync` over SSH, run on the new slot, pulling from the old one.
  ([rsync](https://whatbox.ca/wiki/rsync), [tunnels](https://whatbox.ca/wiki/SSH_Tunneling),
  [Deluge](https://whatbox.ca/wiki/Deluge))
- **Ultra.cc**: SSH and SFTP on port 22, by password or key. Forwarding isn't mentioned on the
  pages read. ([SSH](https://docs.ultra.cc/connection-details/ssh/connect-to-your-ultra-slot-via-ssh),
  [keys](https://docs.ultra.cc/connection-details/ssh/public-key-authentication))
- **Feral**: SSH, SFTP, and FTP with one password. A SOCKS tunnel over SSH is documented.
  ([SSH](https://www.feralhosting.com/wiki/slots/ssh),
  [tunnels](https://www.feralhosting.com/wiki/slots/ssh-tunnels))
- **Seedhost, Bytesized**: not settled by the pages read.

So: SSH with a password is the common ground. Pulling from the new machine is what people do
already. None of these pages says anything about root, so the design never needs it.

## Options for reaching the other machine

1. **SSH from here, built in** (recommended). SFTP reads the files; forwarding inside the same
   connection reaches the client's own remote control, even one that listens only on the machine
   itself. Nothing is installed there, nothing is written there, and no root is needed.
   For it: works on a shared box, gives one encrypted path for files and control, and lets
   the current importers and take-over be reused.
   Against it: SFTP over one connection can be slower than the line, so it needs many requests in
   flight and several files at once. A box that forbids forwarding needs another way to stop
   torrents (below).
2. **`rsync` over the system's `ssh`.** Proven and quick for many small files. It has to be
   installed on both machines, isn't part of Windows, and progress and errors have to be read
   from text. It copies files only, so stopping torrents would need option 1 anyway.
3. **apitorrent on the other machine too.** The best view of that machine: its processes, locks,
   and hard links. But it makes the user install something on a box they are leaving, needs a
   port or a tunnel there, and needs a new protocol between two versions of apitorrent. Worth
   adding later for people who already run it on both; it fits behind the same seam.
4. **FTP or FTPS.** Files only. It can't show what runs there or stop anything.
5. **A mounted folder** (sshfs, NFS). The user can set this up today, but see Findings: the
   importers judge "running" by this machine's processes.

**Recommendation: option 1, and only that at first.**

## The seam

A trait `Machine` in `apitorrent-import`, with one real backend, a new crate `apitorrent-ssh`.
Everything above it knows only the trait:

- `list`, `stat`, `read_link`, and `read(path, range)`: read-only, so nothing can write there.
- `dial(address)`: a stream to a TCP port or Unix socket as that machine sees it.
- `identity`: the name and host key it was confirmed with.

The crate is `russh` 0.66 with `russh-sftp` 4 (both Apache-2.0, released within the last month).
Its client opens forwarded TCP ports and Unix sockets, and signs in with a password,
keyboard-interactive, or a key.

What sits on it:

- **State**: `apitorrent_import::files::Files`, which all the readers go through. For another
  machine it fetches what a reader asks for: the reader runs, everything it asked for that isn't
  here yet is fetched at once, and it runs again, until it has it all. So nobody has to say
  beforehand which files a client has, data folders are only looked at, and a round trip is paid
  for each step from one file to the next, not for each file. Copies are in a private folder
  (mode 0700), deleted when nothing uses them any more. A database copied while it is written is
  copied again, with its log, until both stayed the same.
- **What runs there**: `/proc` read over SFTP, by the same code that reads it here. "Not running"
  counts only when that view is certain. Our own session has to be in it, and the first process has
  to be the system's own (not a container's), or hidden while the client's folder is our own
  user's. Otherwise it "may be running", and decision 6 of `client-imports.md` applies.
- **Stopping torrents**: the same `Installation` and `Remote` code, given a way to dial. It never
  opens a listening port here: on a shared machine, others could use it to reach an rTorrent that
  has no login. Without forwarding: the client's own web address with its login, as today; else
  the user stops them there and its files confirm it, or closes the client.

## How a move goes

1. **Connect**: address, port, username, password or key. The first time, the server's fingerprint
   is shown, and the user confirms it. A different one later stops the move.
2. **Look**: the clients found there appear as the same cards as local ones, with the same preview.
   Data that isn't where the client says (it ran in a container) asks for the path as SSH sees it.
3. **Where to, and does it fit**: the folder here, the layout kept below it. The card shows what
   will be copied, what is free, and what stays free. Not enough space: it won't start; choose
   another folder, or fewer torrents with the wizard's filters. Checked again before each torrent.
4. **For each torrent**, so each moves as soon as it is ready:
   1. Copy its files while it keeps running there. A complete torrent seeds until the switch.
   2. Check every piece the client had. One that fails is copied again, never downloaded.
   3. Ask the client whether it runs, then stop it there, and wait until it has stopped.
   4. If it was unfinished, copy the pieces it got meanwhile, and check those.
   5. Add it here: started if it ran there, paused if it was stopped there.
5. **Report**: what moved, and what didn't, each with its reason and "Try again".

A torrent appears in the list here only at 4.5. Before that, resuming it by hand would download
what is still being copied. Until then the job shows it, with its progress.

**What the user sees** (draft wording, for the Gemini review):

- Before the click, on the card: "Torrents move one at a time. Each keeps running on old-box until
  its files are copied and checked here. Then it stops there and starts here." And: "Until the move
  is done, some run there and some run here."
- During the move, a count of each: "12 moved, running here · 1 copying · 87 still on old-box".
  Those stopped there are counted apart, as they stay stopped here.
- Each torrent says where it is now: on old-box (waiting, copying, or being checked), switching,
  or here.
- Pausing or cancelling says what that leaves: "12 torrents stay here. 88 stay on old-box, as they
  were."
- The report lists what runs here now and what is still on old-box, with the reason.

**Resuming.** The move is kept in the database: machine, client, choices, and where each torrent
is. (Jobs are in memory only today.) A file is written under a temporary name, continues where it
stopped, and gets its own name once complete. The piece check has the last word. After a crash
between stopping there and starting here, the record says it ran there, so it is started here.

**Files already here** are never overwritten. If a torrent's files are all there (someone ran
`rsync` first), their pieces are checked and nothing is copied. If only some are, or they don't
check out, that torrent stays on the other machine, and the report says what is in the way.

### How it is built (step 4, `apitorrent-core/src/moving/`)

- **Copying is by piece, not by file.** What the client says it has is fetched, checked against the
  torrent's hashes in memory, and only then written (`PieceHashes`, `Layout`, and `FileStorage` from
  the engine). Pieces it doesn't have aren't copied. A piece that is wrong three times is damaged
  there: the torrent stays, with that reason.
- **Resuming** checks what is here and fetches the rest. No list of what was copied is kept, so
  none can be wrong.
- **Until the switch**, files are in `.apitorrent-moving/<id>` in the folder they go to, on the same
  volume. At the switch they are renamed into place, never over anything.
- **Skipped files** aren't copied, apart from the pieces of them that the client has in full. Their
  bytes in pieces shared with a wanted file come from the file or the client's part store there,
  and go into apitorrent's.
- **After the stop**, its state is read again. Pieces it has since are copied. In files written
  after the state was saved, the other missing pieces are tried too, once.
- **Database**: `moves` (machine, client, choices, never a login) and `move_torrents` (state, whether
  it ran there, why it failed). That it ran is recorded before it is asked to stop.
- **Afterwards** its row in `imported` names the machine and is marked released, so nothing asks the
  old client again.

## Decisions (made by the agent; the user can overrule)

1. This machine pulls. The other one is only read, apart from asking its client to stop torrents.
2. Nothing is ever deleted there. The report says the old copy can go once the user is happy.
3. No commands are run there, so SFTP-only accounts work for all but forwarding.
4. Whoever may import into a space today (its admins) may do this.
5. A torrent whose client can't be asked is copied and checked, then waits, with the reason.
6. The user's own private key is never asked for. See "Going by the recommendation".
7. The copy can be stopped and gone on with. A speed limit of its own isn't built; it can come
   later.
8. The connection isn't tied to the bound network interface, like today's imports from clients on
   this network. The user named the machine it goes to.
9. Fetching a torrent from peers instead isn't offered in a move. Someone who wants that adds the
   torrent here themselves.
10. Data here may take more space than there: files hard-linked under two names look like two files
    over SFTP. The existing duplicate-file merging can join them afterwards.

## Going by the recommendation (asked, not answered)

The user approved the build without answering these two, so it goes by what was recommended. Either
can still change.

1. **Credentials.** A password is held in memory only, as logins are today, and asked for again
   after a restart. For a move that carries on by itself, apitorrent makes a key for that machine and
   space, and shows a line to add to `~/.ssh/authorized_keys` there. Its private half is kept here, readable
   only by apitorrent, and deleted when nothing is left to move from there.
2. **After the switch, the old client isn't asked again.** On one machine, every start here first
   asks the old client, because both use the same files. Here the files are separate, and the old
   machine will likely be gone. Once a torrent was seen to stop there, it starts here freely. If
   someone resumes it there, its tracker sees two clients.

## Open questions

None.

## Steps

1. [x] `Machine` and the SSH backend: sign-in, host key, reading, dialing. Tests against an
   in-process server, then OpenSSH in a container. Measure speed over a slow, distant link
   (`netem`) before going on.
2. [x] Read a client's state from there: all clients, discovery included.
3. [x] The take-over code dials through `Machine`. All clients that can be asked.
4. [x] The move itself: database, space check, copying, checking, switching, resuming. Tests that
   stop it at every step.
5. [x] API and command line (`apitorrentd import <client> --from user@host`).
6. [x] Cards, wizard, and progress, as in "What the user sees". Gemini review of the copy.
7. [x] Every real client in containers: complete, unfinished, stopped, skipped files, cut
   connection, daemon killed, full disk, changed host key, no forwarding.
8. [x] README, `docs/architecture.md`, `docs/features.json`; tick it in `client-imports.md`.

## Findings

- Reading the code (`clients/remote.rs`, `reach`): with a folder mounted or copied from another
  machine and no address given, this machine's processes say the client isn't running, and that
  counts as "not running". Not reproduced. Logged in `ISSUES.md`.
- `reqwest` 0.13 can't be handed a ready stream (it has `unix_socket` and `connector_layer`), so
  the HTTP remotes probably need `hyper` on the dialed stream. Settle in step 3.
- `russh` with only its crypto provider's feature (`ring`, now `aws-lc-rs`) has a short list of
  algorithms. RSA and ECDSA host keys and
  AES need their own features. Settle in step 1.
- Tried 2026-12-20 against OpenSSH (Debian trixie) in a container, from the build host: password, move
  key, `/proc` over SFTP, a forwarded port and socket, and a server that forbids forwarding. The
  move key works with `restrict,port-forwarding,command="internal-sftp"`, so it can't run anything.
- **Speed**: 230 to 360 MB/s with no delay. With 150 ms there and back at 1 Gbit/s: 400 MB in 28 to
  30 s, where one plain TCP connection takes 27 s and OpenSSH's `sftp` 36 s. So one connection is
  the limit, not SFTP: the copier can use a few connections for one torrent (step 4).
- A server that forbids forwarding says so for a port, but for a socket OpenSSH answers as if
  nothing listened.
- `russh-sftp` keeps file names as bytes only with its `raw-string` feature.
- `ImportOrigin` is a client and a folder; it needs the machine too, and so does the `imported`
  table (a migration).

- `tempfile` makes folders by the umask (0775 on Debian), so a folder with copies of a client's
  files needs its permissions set (`files::private_dir`). That holds for the copy of
  `torrents.db` made for an import on this machine too.
- The readers' tests run twice, on this machine's files and through `apitorrent_import::testing`,
  a folder that stands in for another machine, and must say the same.
- Another machine is taken to run Linux. One without `/proc` is read, and its clients count as "may
  be running".

- Stopping a move keeps what was copied. Going on needs a new sign-in, unless there is a key.
- The search for files no torrent uses skips `.apitorrent-moving` by its name. While the files of a
  torrent get their names here, no torrent has them yet, so the search says to look again later.
- Real clients in containers (Debian trixie): Transmission, qBittorrent, Deluge, and rTorrent pass
  all six cases. The harness is `interop.py`, kept outside the repo.
  Torrents added stopped to qBittorrent and Deluge aren't checked by themselves; the harness asks
  for a recheck. Deluge gives no piece list for a complete torrent.
- A move can end before the request that started it is answered. So the answer always names its job.
- A server that forbids forwarding: nothing moves, even what is stopped there, because the client
  can't confirm it. The reason says to close the client there.

## Things not to do

- Don't write to the other machine, or delete anything there.
- Don't open a listening port here for the tunnel.
- Don't log a password or key, or put one in an error or a job.
- Don't retry a refused login by itself: shared boxes ban addresses for it.
- Leave pieces shared by a wanted and a skipped file, and the real µTorrent test, to the thread
  "One-click import from a client found on the server".
