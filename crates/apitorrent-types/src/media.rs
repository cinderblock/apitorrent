//! Sharing films, music, and pictures: with the TVs on a network (DLNA), and between apitorrent
//! servers.

use apitorrent_text::Text;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

use crate::spaces::SpaceId;

/// Which torrents' media is shared, and whether TVs find it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct MediaSettings {
    /// What TVs see, and what a token for playing media can read. Empty: nothing.
    pub shared: Vec<MediaShare>,
    /// Folders on this server whose media is shared too, for files that belong to no torrent.
    pub folders: Vec<MediaFolder>,
    /// The media server for TVs.
    pub tvs: TvSettings,
    /// Copies of what TVs play from other servers.
    pub cache: MediaCacheSettings,
    /// Covers for films and shows.
    pub covers: MediaCoverSettings,
    /// Large files over UDP, for other apitorrent servers.
    pub udp: MediaUdpSettings,
}

/// Sending the shared media over UDP too, to other apitorrent servers that show it. On a long
/// connection that loses packets it can be much faster than HTTPS. They try both, and use what
/// is faster. It is encrypted, and needs the same token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct MediaUdpSettings {
    /// Off, nothing listens.
    pub enabled: bool,
    /// The UDP port. It has to be open to the internet, on the router and in the firewall, at
    /// each address of this server that the other one knows.
    pub port: u16,
}

pub const MEDIA_UDP_PORT: u16 = 8744;

impl Default for MediaUdpSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            port: MEDIA_UDP_PORT,
        }
    }
}

/// `GET /media/shared/udp`: how to get the content of files over UDP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MediaUdpOffer {
    /// The UDP port, at the address this was asked at.
    pub port: u16,
    /// The SHA-256 hash of the key the server has there (its `SubjectPublicKeyInfo`), in hex. It
    /// is a new one after each start.
    pub key: String,
}

/// How sending over UDP is doing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MediaUdpStatus {
    /// The port it listens on; null while it doesn't.
    pub port: Option<u16>,
    /// Why it can't listen. It keeps trying.
    pub problem: Option<Text>,
}

/// Covers for the shared films, shows, seasons, and episodes, from The Movie Database (TMDB).
/// Pictures next to the files, such as `poster.jpg`, are shown without it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct MediaCoverSettings {
    /// TMDB is asked for the titles and years in the shared films' names.
    pub enabled: bool,
    /// An API read access token of a TMDB account. Write-only: the API never sends it back (see
    /// `token_set`). A settings update without it keeps the stored one; an empty string removes
    /// it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub token: Option<String>,
    /// Read-only: whether a token is stored. Ignored in updates.
    pub token_set: bool,
}

/// Copies of the films and music that TVs play from other servers. A film that starts playing
/// is downloaded whole, as fast as it comes, and played from the copy, so it goes on when the
/// connection doesn't.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct MediaCacheSettings {
    /// Turning it off deletes the copies.
    pub enabled: bool,
    /// The folder on this server that the copies' own folder is made in. Empty: the server's
    /// data folder. Moving it deletes the copies.
    pub folder: String,
    /// The most bytes all copies take, at least 1 GiB. What was played longest ago makes room
    /// first. 0 is no limit: they take what the disk has, and leave `minFreeSpace` free on it,
    /// or 5 GiB if that is more.
    #[ts(type = "number")]
    pub max_size: u64,
}

impl Default for MediaCacheSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            folder: String::new(),
            max_size: 50 << 30,
        }
    }
}

/// Torrents whose films, music, and pictures are shared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MediaShare {
    #[ts(type = "number")]
    pub space: SpaceId,
    /// Only those with this label; null: all in the space.
    #[serde(default)]
    pub label: Option<String>,
}

/// A folder on this server whose films, music, and pictures are shared, with all that is in it.
/// It is only read. A file in it that belongs to a torrent here is left out: it is shared if its
/// torrent is. Links in it aren't followed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MediaFolder {
    /// Its full path.
    pub path: String,
    /// The space it is shared from: a token for playing media sees what its space shares.
    #[ts(type = "number")]
    pub space: SpaceId,
}

/// The media server for the TVs, consoles, and players on a network (DLNA). They don't sign
/// in: whoever is on the network can see and play what is shared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct TvSettings {
    /// Off, nothing listens and nothing is announced.
    pub enabled: bool,
    /// The network interface whose network it is for, such as `eth0`. Only devices on that
    /// network are answered.
    pub interface: String,
    /// More network interfaces whose networks it is for too, such as `eth0.20`. The port is the
    /// same on each, and only devices on these networks are answered.
    pub more_interfaces: Vec<String>,
    /// The TCP port the media is served on.
    pub port: u16,
    /// What TVs call it. Empty: `apitorrent`.
    pub name: String,
    /// The subtitle files of a film go with it. TVs are told of them, and players that look for
    /// one next to the film, under its name, find it there.
    pub subtitles: bool,
}

pub const TV_PORT: u16 = 8743;

impl Default for TvSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            interface: String::new(),
            more_interfaces: Vec::new(),
            port: TV_PORT,
            name: String::new(),
            subtitles: true,
        }
    }
}

impl TvSettings {
    /// All the interfaces it is for, each once: `interface` first.
    pub fn interfaces(&self) -> Vec<&str> {
        let mut all = Vec::new();
        for i in std::iter::once(&self.interface).chain(&self.more_interfaces) {
            let i = i.trim();
            if !i.is_empty() && !all.contains(&i) {
                all.push(i);
            }
        }
        all
    }
}

/// How the media server for TVs is doing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum TvState {
    #[default]
    Off,
    On,
    /// Its network interface is missing, off, or has no IPv4 address. It starts once there is
    /// one.
    NoNetwork,
    /// It can't listen (see `TvStatus.problem`). It keeps trying.
    Failed,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TvStatus {
    /// This, the address, and the problem are those of the first of `networks`.
    pub state: TvState,
    /// The address it is at, with the port.
    pub address: Option<String>,
    /// The address is one on the internet, so what the router lets in could reach it.
    pub public: bool,
    pub problem: Option<Text>,
    /// How many devices are getting a file right now, on all networks.
    pub playing: u32,
    /// How it is doing on each network interface it is for, in the order of the settings. Empty
    /// while it is off.
    pub networks: Vec<TvNetworkStatus>,
}

/// How the media server for TVs is doing on one of its networks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TvNetworkStatus {
    /// The interface, as the settings name it.
    pub interface: String,
    pub state: TvState,
    /// The address it is at there, with the port.
    pub address: Option<String>,
    /// The address is one on the internet, so what the router lets in could reach it.
    pub public: bool,
    pub problem: Option<Text>,
}

/// `GET /media/status`: the media server for TVs, and the other servers whose media is shown.
/// For server admins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MediaStatus {
    pub tvs: TvStatus,
    pub servers: Vec<MediaServer>,
    pub cache: MediaCacheStatus,
    /// The shared folders, in the order of the setting.
    pub folders: Vec<MediaFolderStatus>,
    pub covers: MediaCoverStatus,
    pub udp: MediaUdpStatus,
}

/// Another computer or server that this server's shared media goes to. Each has an API token of
/// its own for that (`purpose: "media"`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MediaRemote {
    /// The id of its token. Once that is revoked, it has no access any more.
    pub token: String,
    /// What the token is called.
    pub name: String,
    /// Whose token it is: the user's display name.
    pub user: String,
    /// It is the token of whoever asks, who can revoke it.
    pub yours: bool,
    /// The space whose shared media it gets.
    #[ts(type = "number")]
    pub space: SpaceId,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number | null")]
    pub last_used_at: Option<i64>,
    /// How many files, or parts of files, are being sent to it now.
    pub transfers: u32,
    /// Bytes per second that go to it now.
    #[ts(type = "number")]
    pub speed: u64,
    /// The addresses it is connected from now. Without a transfer, the one it last asked from
    /// since the server started. Through a relay, it is the relay's.
    pub addresses: Vec<String>,
    /// Bytes of files sent to it in the last 24 hours, counted by the hour.
    #[ts(type = "number")]
    pub last_day: u64,
    /// The same for the last 30 days.
    #[ts(type = "number")]
    pub last_month: u64,
    /// The same since the token was made.
    #[ts(type = "number")]
    pub total: u64,
}

/// How looking for covers is going.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MediaCoverStatus {
    /// How many shared films and shows there are to look for, each counted once.
    pub titles: u32,
    /// How many of them have a cover from TMDB.
    pub found: u32,
    /// Some are being looked for.
    pub looking: bool,
    /// Why no more can be looked for now.
    pub problem: Option<Text>,
}

/// What was found in a shared folder.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MediaFolderStatus {
    pub path: String,
    /// How many films, songs, and pictures are in it, also those of torrents; null while it is
    /// looked through for the first time.
    pub files: Option<u32>,
    /// Why it can't be read.
    pub problem: Option<Text>,
}

/// The copies of what TVs play from other servers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MediaCacheStatus {
    /// The folder they are in; null when nothing is kept.
    pub folder: Option<String>,
    /// How many films, songs, and pictures are here whole.
    pub files: u32,
    /// How many are still being downloaded.
    pub downloading: u32,
    /// What all of it takes.
    #[ts(type = "number")]
    pub size: u64,
    /// Why nothing, or not everything, can be kept.
    pub problem: Option<Text>,
}

/// Another apitorrent server whose shared media TVs see here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MediaServer {
    pub id: String,
    /// The name of its folder on TVs.
    pub name: String,
    /// All it can be reached at, such as its own and a relay near this server.
    pub addresses: Vec<MediaAddress>,
    /// The first of `addresses`, for apps from before there was that.
    pub url: String,
    /// The others, for the same apps.
    pub other_urls: Vec<String>,
    /// The address that transfers take now; null while there is only one, or none was measured.
    pub fastest_url: Option<String>,
    /// The proxy of that address, since one address can be there with and without.
    pub fastest_proxy: Option<String>,
    /// Transfers go over UDP now, because that is faster.
    pub over_udp: bool,
    /// The pairing code of the key it must have; null: its certificate is checked against the
    /// authorities this system trusts.
    pub pairing_code: Option<String>,
    /// Why it couldn't be asked the last time.
    pub problem: Option<Text>,
}

/// One address of another apitorrent server.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MediaAddress {
    /// `https://…`.
    pub url: String,
    /// Those with the lowest number are used while one of them works, and then those with the
    /// next. Those without one come last. Among equals, copies come from the fastest.
    #[serde(default)]
    #[ts(type = "number | null")]
    pub priority: Option<u16>,
    /// What copies come over by this address; null: whichever is faster. Everything else is HTTPS
    /// over TCP.
    #[serde(default)]
    pub transport: Option<MediaTransport>,
    /// The proxy it is reached through: `socks5h://…`, `socks5://…` (which looks names up here), or
    /// `http://…`, with a username and password if it wants them, or `system` for the one that the
    /// machine this server runs on is set to use. Null: none. Everything goes over TCP then. The
    /// password is never sent back: `*****` stands for it, and keeps it in a change.
    #[serde(default)]
    pub proxy: Option<String>,
}

impl std::fmt::Debug for MediaAddress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Not the username and password.
        let proxy = self.proxy.as_deref();
        let proxy = proxy.map(|p| p.rsplit_once('@').map_or(p, |(_, host)| host));
        f.debug_struct("MediaAddress")
            .field("url", &self.url)
            .field("priority", &self.priority)
            .field("transport", &self.transport)
            .field("proxy", &proxy)
            .finish()
    }
}

/// What copies of films come over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum MediaTransport {
    Tcp,
    Udp,
}

/// `POST /media/servers`: show another server's shared media.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AddMediaServerRequest {
    pub name: String,
    /// Its address, `https://…`.
    pub url: String,
    /// A token for playing media, made on that server.
    pub token: String,
    /// The pairing code of its key, for a certificate no authority vouches for. With one, only
    /// a server that has that key is accepted.
    #[serde(default)]
    pub pairing_code: Option<String>,
    /// The proxy it is reached through, as in `MediaAddress`.
    #[serde(default)]
    pub proxy: Option<String>,
}

/// `PATCH /media/servers/{id}`: change what is known about another server.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ChangeMediaServerRequest {
    /// All addresses it can be reached at: one at least. Its token is sent to each, so they have
    /// to be yours, and their certificates are all checked the same way.
    pub addresses: Vec<MediaAddress>,
    /// A new token, such as after the old one was rolled there; null: it keeps the one it has.
    #[serde(default)]
    pub token: Option<String>,
}

/// What an entry in the shared media is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum MediaKind {
    Folder,
    Video,
    Audio,
    Image,
    Subtitle,
}

/// A folder of shared media, or a file in one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MediaEntry {
    /// It says nothing about the torrent the file is from.
    pub id: String,
    /// The folder it is in; null for the top.
    pub parent: Option<String>,
    pub title: String,
    pub kind: MediaKind,
    /// How many entries are in a folder.
    #[serde(default)]
    pub entries: Option<u32>,
    /// The end of a file's name, which says its format: `mkv`.
    #[serde(default)]
    pub ending: Option<String>,
    /// What the file itself is called, without its folders: `Film.2020.1080p.mkv`. Null for a
    /// folder, and from a server that doesn't say it.
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    #[ts(type = "number | null")]
    pub size: Option<u64>,
    /// When its torrent was added, or the file in a shared folder last changed. In ms since the
    /// Unix epoch.
    #[serde(default)]
    #[ts(type = "number | null")]
    pub added_at: Option<i64>,
    /// Of a film.
    #[serde(default)]
    pub subtitles: Vec<MediaSubtitle>,
    /// Its cover, or an episode's still; null when it has none.
    #[serde(default)]
    pub cover: Option<MediaCover>,
}

/// The picture of an entry in the shared media: `GET /media/shared/{id}/cover`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MediaCover {
    /// It names the picture and its format, such as `a1b2.jpg`. Another picture has another name.
    pub name: String,
    /// There are two sizes: at most 160 pixels wide and high with `size=small`, and at most 1024
    /// by 768 without it. Otherwise there is one, of any size.
    pub small: bool,
}

/// A film's subtitles: a file of the shared media too, which no folder lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MediaSubtitle {
    pub id: String,
    pub ending: String,
    /// What the file itself is called, without its folders. Null from a server that doesn't say
    /// it.
    #[serde(default)]
    pub name: Option<String>,
}

/// Part of a folder, or of what a search found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MediaPage {
    pub entries: Vec<MediaEntry>,
    /// How many there are in all.
    pub total: u32,
}
