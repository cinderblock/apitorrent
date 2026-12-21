# apitorrent on a NAS

These files run the [Docker image](../../README.md#docker) (amd64 and arm64) on Synology, Unraid, TrueNAS, and QNAP:

| System | File |
| --- | --- |
| Synology (Container Manager) | [`synology.yaml`](synology.yaml) |
| Unraid | [`unraid.xml`](unraid.xml) |
| TrueNAS | [`truenas.yaml`](truenas.yaml) |
| QNAP (Container Station 3) | [`qnap.yaml`](qnap.yaml) |

They were started with Docker on Linux, not on each NAS. The menu names come from each maker's documentation. If a step
differs on yours, please [open an issue](https://github.com/cinderblock/apitorrent/issues).

## What the files set up

- **The web interface** is at `https://<the NAS's address>:8742`, encrypted with a certificate apitorrent makes for
  itself. Your browser warns about it the first time; accept the warning to go on. The desktop app has you compare a code
  with the one in the container's log instead.
- **The NAS's address:** apitorrent answers only at the addresses you list, which keeps other websites from reaching it
  through your browser. Set `APITORRENT_PUBLIC_HOSTS` to the NAS's IP address, plus its name if you use one, without
  `https://` or a port: `192.168.1.5,nas.local`. Give the NAS a fixed address in your router, or change this when the
  address changes.
- **Signing in:** passwords are allowed, because browsers offer passkeys only at a domain name with a certificate they
  trust. To use passkeys, put the NAS's reverse proxy in front, with a certificate for a domain name
  ([how](../../README.md#reaching-it-from-other-machines)).
- **Two folders:** apitorrent keeps its database in `/config` and downloads in `/downloads`. Create a folder on the NAS for
  each first, and let the container's user write to both. That user is the `user:` line, or `--user` on Unraid.
- **Ports:** 28742 (TCP and UDP) for peers, and 28743 (UDP) for the DHT. Forward 28742 in your router so that peers can
  reach you.

## Synology

DSM 7.2 or newer, with Container Manager.

1. In File Station, create `docker/apitorrent/config` and `docker/apitorrent/downloads` (or choose a downloads folder you
   already have).
2. Find the numbers of the user who should own the files: turn on SSH in Control Panel → Terminal & SNMP, sign in as an
   administrator, and run `id <user>`. Note the `uid` and the `gid`, such as `1026` and `100`. Then turn SSH off again if
   you don't use it.
3. In Control Panel → Shared Folder → Edit → Permissions, give that user Read/Write access to the shared folders you use.
4. In Container Manager → Project → Create, name it `apitorrent`, choose `docker/apitorrent` as the path, and paste
   [`synology.yaml`](synology.yaml) as the compose file. Change `user:` to
   `"<uid>:<gid>"`, `APITORRENT_PUBLIC_HOSTS` to the NAS's address, and the `/volume1/...` paths if yours differ. You
   don't need the Web Station portal. Finish the wizard to start it.
5. Continue with [the first sign-in](#the-first-sign-in).

**To update:** Container Manager → Image → select the image → Action → Update.

## Unraid

1. Open the web terminal and save the template:

   ```sh
   wget -O /boot/config/plugins/dockerMan/templates-user/my-apitorrent.xml \
     https://raw.githubusercontent.com/cinderblock/apitorrent/master/packaging/nas/unraid.xml
   ```

2. Docker → Add Container → Template: choose `apitorrent` under "User templates".
3. Fill in "Server address", such as `192.168.1.5`, and check "Configuration" and "Downloads". Both folders must exist, and
   `nobody:users` must be able to write to them: the container runs as that user (`--user 99:100`), like most on Unraid.
   Then choose Apply.
4. Continue with [the first sign-in](#the-first-sign-in).

**To update:** Docker → Check for Updates, then update the container.

## TrueNAS

1. Create a dataset for the configuration and one for downloads, with the "Apps" preset. They then belong to the `apps`
   user (568), which the file uses.
2. Apps → Discover Apps → the three dots next to Custom App → Install via YAML. Name it `apitorrent`, and paste
   [`truenas.yaml`](truenas.yaml). Change `/mnt/tank/...` to your datasets, and
   `APITORRENT_PUBLIC_HOSTS` to the NAS's address.
3. Continue with [the first sign-in](#the-first-sign-in).

**To update:** Apps → select apitorrent → the three dots in Application Info → Update.

## QNAP

1. In File Station, create `Container/apitorrent/config` and `Container/apitorrent/downloads`.
2. Find the numbers of the user who should own the files: sign in over SSH and run `id <user>`. Note the `uid` and the
   `gid`, such as `1000` and `100`. Give that user read and write access to the shared folder.
3. Container Station → Applications → Create: name it `apitorrent`, and paste [`qnap.yaml`](qnap.yaml). Change `user:` to
   `"<uid>:<gid>"`, and `APITORRENT_PUBLIC_HOSTS` to the NAS's address. The paths must begin with `/share/`. Then create
   it, which starts the container.
4. Continue with [the first sign-in](#the-first-sign-in).

**To update:** Container Station → Images → pull `ghcr.io/cinderblock/apitorrent:latest`, then Applications → the menu next
to apitorrent → Recreate.

## The first sign-in

1. Open the container's log in the NAS's web interface. It shows a setup link, `https://localhost:8742/setup#token=…`.
2. Put your NAS's address in place of `localhost`, open the link, and accept the warning about the certificate.
3. Create the first admin. The token works once and lasts ten minutes; the log shows a new one when it runs out.

In the desktop app, add a server at `https://<the NAS's address>:8742`, and compare the code it shows with the one in the
log.

**If the page says `unknown_host`,** add the address from the browser's address bar to `APITORRENT_PUBLIC_HOSTS`, and
recreate the container.

**If the container stops right away,** the log says why. Most often its user can't write to `/config`.
