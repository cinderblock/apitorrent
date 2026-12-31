// The config file of `apitorrent-dlnad`, the small program that shows this server's shared media to
// TVs on another network: what the dialog asks for, and the file it writes. No React here.

import { t } from "@lingui/core/macro";

import type { MediaAddress } from "../api/generated/MediaAddress";
import type { TlsStatus } from "../api/generated/TlsStatus";
import { address, addressProblem, filledIn } from "./addresses";
import { TV_PORT } from "./media";

/** The name the program looks for, in its own folder. */
export const CONFIG_FILE = "apitorrent-dlnad.yml";
export const INSTALLER = "install-dlnad.sh";
const RELEASE = "https://github.com/cinderblock/apitorrent/releases/latest";
export const INSTALLER_URL = `${RELEASE}/download/${INSTALLER}`;
export const DOWNLOADS_URL = RELEASE;
export const INSTALL_COMMAND = `sudo sh ${INSTALLER}`; // oxlint-disable-line lingui/no-unlocalized-strings -- a command

export interface TvBoxDraft {
  /** All that this server can be reached at. */
  addresses: MediaAddress[];
  /** What TVs call this server. */
  name: string;
  copies: boolean;
  /** GiB; 0 for no limit. */
  maxSize: number;
  pairingCode: string;
  /** Interface names; none for the home network's. */
  interfaces: string[];
  port: number;
  /** GiB that stay free on the disk; 0 for what is usual. */
  minFree: number;
  /** Where the copies go; "" for next to the config file. */
  folder: string;
}

export const NEW_TV_BOX: TvBoxDraft = {
  addresses: [address("")],
  name: "",
  copies: true,
  maxSize: 50,
  pairingCode: "",
  interfaces: [],
  port: TV_PORT,
  minFree: 0,
  folder: "",
};

/** The page's own address, if another machine could use it: with HTTPS, and not this computer's. */
export function reachable(url: string): string {
  let u: URL;
  try {
    u = new URL(url);
  } catch {
    return "";
  }
  const here = u.hostname === "localhost" || u.hostname.endsWith(".localhost") || u.hostname === "[::1]" || u.hostname.startsWith("127.");
  return u.protocol === "https:" && !here ? u.href.replace(/\/$/, "") : "";
}

/** The code that the program needs to trust the server: only a certificate the server made itself needs one. */
export function codeOf(tls: TlsStatus | null): string {
  const c = tls?.enabled ? tls.certificate : null;
  return c?.source === "selfSigned" ? c.pairingCode : "";
}

/** What the program would refuse, said while it can still be changed. */
export function tvBoxProblem(d: TvBoxDraft): string | null {
  const wrong = addressProblem(d.addresses);
  if (wrong !== null) return wrong;
  if (d.copies && d.maxSize > 0 && d.maxSize < 1) return t`The size limit must be at least 1 GiB, or blank for no limit.`;
  return null;
}

/** A YAML string: one in JSON is one in YAML too. Always in quotes, so that nothing is taken for a number. */
const text = (s: string) => JSON.stringify(s);
const list = (all: readonly string[]) => `[${all.map(text).join(", ")}]`;

/* oxlint-disable lingui/no-unlocalized-strings -- a config file */
/** One entry of the list of addresses: the address alone when there is nothing to say about it. */
function entry({ url, priority, transport, proxy }: MediaAddress): string[] {
  if (priority === null && transport === null && proxy === null) return [`    - ${text(url)}`];
  const more = [priority === null ? [] : `      priority: ${priority}`, transport === null ? [] : `      transport: ${transport}`, proxy === null ? [] : `      proxy: ${text(proxy)}`];
  return [`    - url: ${text(url)}`, ...more.flat()];
}

/** The file, with the token in it. Its comments are English, as the program's own are. */
export function tvBoxConfig(d: TvBoxDraft, token: string): string {
  const [code, name, folder] = [d.pairingCode.trim(), d.name.trim(), d.folder.trim()];
  const lines = [
    "# The settings of apitorrent-dlnad, made in Settings → Media of the server below.",
    `# Keep this file as ${CONFIG_FILE} next to the program. It has an API token, so keep it private.`,
    "# `apitorrent-dlnad --example` explains every setting.",
    "",
    "upstream:",
    "  urls:",
    ...filledIn(d.addresses).flatMap(entry),
    `  token: ${text(token)}`,
    code ? `  pairing-code: ${text(code)}` : null,
    "",
    "tv:",
    `  interfaces: ${list(d.interfaces.length > 0 ? d.interfaces : ["auto"])}`,
    name ? `  name: ${text(name)}` : null,
    d.port > 0 && d.port !== TV_PORT ? `  port: ${d.port}` : null,
  ];
  if (d.copies) {
    lines.push(
      "",
      "cache:",
      d.maxSize > 0 ? `  max-size: "${d.maxSize} GiB"` : null,
      // One of the two has to be there, or nothing is copied. This much stays free anyway.
      d.minFree > 0 || d.maxSize === 0 ? `  min-free-space: "${d.minFree || 5} GiB"` : null,
      folder ? `  folder: ${text(folder)}` : null,
    );
  }
  return `${lines.filter((l) => l !== null).join("\n")}\n`;
}
/* oxlint-enable lingui/no-unlocalized-strings */
