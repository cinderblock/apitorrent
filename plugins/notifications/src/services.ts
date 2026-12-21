/** The services a message can go to, and what each wants to receive. */

import { isApitorrentError, isNotCapable, type Api, type Email } from "@apitorrent/plugin-sdk";

import { clipBytes, compose, MAX_NAME, oneLine, withoutAddresses, type Notice } from "./message";

export interface Settings {
  onAdded: boolean;
  onFinished: boolean;
  onError: boolean;
  ntfyTopic?: string;
  ntfyServer: string;
  ntfyToken?: string;
  emailTo?: string;
  emailServer?: string;
  emailSecurity: "TLS" | "STARTTLS";
  emailUsername?: string;
  emailPassword?: string;
  emailFrom?: string;
  discordWebhookUrl?: string;
  webhookUrl?: string;
  webhookAuthorization?: string;
}

export interface WebRequest {
  url: string;
  authorization?: string;
  body: unknown;
}

export type Outgoing = WebRequest | { email: Email };

export interface Service {
  name: string;
  /** Every event gets its own message; otherwise those close together share one. */
  each: boolean;
  /** What to send, or null when the service isn't set up. */
  outgoing: (settings: Settings, notices: Notice[]) => Outgoing | null;
}

/** ntfy turns a message over 4,096 bytes into an attachment. */
const NTFY_MAX_BYTES = 3500;
/** Discord takes 4,096 characters. */
const DISCORD_MAX_CHARS = 4000;

const NTFY_TAGS: Record<Notice["kind"], string> = {
  added: "inbox_tray",
  finished: "white_check_mark",
  error: "warning",
  test: "wave",
};
const DISCORD_COLORS: Record<Notice["kind"], number> = {
  added: 0x3b82f6,
  finished: 0x22c55e,
  error: 0xef4444,
  test: 0x8b5cf6,
};

/** What stands out in a message about several things: an error, if there is one. */
const foremost = (notices: Notice[]) => (notices.some((n) => n.kind === "error") ? "error" : notices[0]!.kind);

/** Text Discord shows as it is: no formatting, links, mentions, or emoji from a name. */
export const discordText = (text: string) => text.replace(/[\\*_~`|>#[\]()<:@]/g, "\\$&");

const ntfy: Service = {
  name: "ntfy",
  each: false,
  outgoing(s, notices) {
    const topic = s.ntfyTopic?.trim();
    if (!topic) return null;
    const { title, lines } = compose(notices);
    const kind = foremost(notices);
    const token = s.ntfyToken?.trim();
    // As JSON to the server's root, so the topic isn't in the URL.
    return {
      url: s.ntfyServer.trim(),
      authorization: token && `Bearer ${token}`,
      body: {
        topic,
        title,
        message: clipBytes(lines.join("\n"), NTFY_MAX_BYTES),
        tags: [NTFY_TAGS[kind]],
        priority: kind === "error" ? 4 : 3,
      },
    };
  },
};

const email: Service = {
  name: "Email",
  each: false,
  outgoing(s, notices) {
    const server = s.emailServer?.trim();
    const to = (s.emailTo ?? "").split(",").map((a) => a.trim()).filter(Boolean);
    if (!server || to.length === 0) return null;
    const { title, lines } = compose(notices);
    // An inbox shows subjects, so a single torrent's name is in it.
    const torrent = notices.length === 1 ? notices[0]!.torrent : null;
    const username = s.emailUsername?.trim();
    const from = s.emailFrom?.trim() || (username?.includes("@") ? username : to[0]!);
    return {
      email: {
        server,
        security: s.emailSecurity === "STARTTLS" ? "starttls" : "tls",
        username,
        password: s.emailPassword,
        from: from.includes("<") ? from : `apitorrent <${from}>`,
        to,
        subject: torrent ? `${title}: ${oneLine(torrent.name, MAX_NAME)}` : title,
        text: `${lines.join("\n")}\n`,
      },
    };
  },
};

const discord: Service = {
  name: "Discord",
  each: false,
  outgoing(s, notices) {
    const url = s.discordWebhookUrl?.trim();
    if (!url) return null;
    const { title, lines } = compose(notices);
    let description = "";
    for (const line of lines) {
      const next = `${description}${description && "\n"}${discordText(line)}`;
      if (next.length > DISCORD_MAX_CHARS) break;
      description = next;
    }
    return {
      url,
      body: {
        embeds: [
          {
            title,
            description,
            color: DISCORD_COLORS[foremost(notices)],
            timestamp: new Date(notices.at(-1)!.time).toISOString(),
          },
        ],
        // Nobody is pinged, whatever a torrent is called.
        allowed_mentions: { parse: [] },
      },
    };
  },
};

const webhook: Service = {
  name: "Webhook",
  each: true,
  outgoing(s, notices) {
    const url = s.webhookUrl?.trim();
    if (!url) return null;
    const notice = notices[0]!;
    const { title, lines } = compose([notice]);
    const t = notice.torrent;
    return {
      url,
      authorization: s.webhookAuthorization?.trim(),
      body: {
        event: notice.kind,
        time: new Date(notice.time).toISOString(),
        title,
        message: lines.join("\n"),
        torrent: t && {
          id: t.id,
          name: t.name,
          infoHashV1: t.infoHashV1,
          infoHashV2: t.infoHashV2,
          size: t.size,
          label: t.label,
          tags: t.tags,
          savePath: t.savePath,
          error: t.error === null ? null : withoutAddresses(t.error),
        },
      },
    };
  },
};

export const SERVICES: readonly Service[] = [ntfy, email, discord, webhook];

/** How one attempt went. `problem` never holds a secret. */
export type Attempt = { ok: true } | { ok: false; problem: string; again: boolean; waitMs?: number };

/** The longest a server's `Retry-After` is followed. */
const MAX_WAIT_MS = 10 * 60 * 1000;

function retryAfter(r: Response): number | undefined {
  const value = r.headers.get("retry-after");
  if (!value) return undefined;
  const ms = /^\d+(\.\d+)?$/.test(value) ? Number(value) * 1000 : Date.parse(value) - Date.now();
  return Number.isFinite(ms) ? Math.min(Math.max(ms, 0), MAX_WAIT_MS) : undefined;
}

/** An error's text without addresses' paths and without any secret. */
function safeText(error: unknown, settings: Settings): string {
  let text = error instanceof Error ? error.message : String(error);
  const secrets = [
    settings.webhookUrl,
    settings.discordWebhookUrl,
    settings.webhookAuthorization,
    settings.ntfyTopic,
    settings.ntfyToken,
    settings.emailPassword,
  ].flatMap((s) => (s?.trim() ? [s.trim()] : []));
  // Before the addresses, which would leave half of a secret that has one inside.
  for (const secret of secrets) text = text.replaceAll(secret, "…");
  return oneLine(withoutAddresses(text), 300);
}

function hint(status: number): string {
  if (status === 401 || status === 403) return ": access was denied. Check the access token, the Authorization header, or the webhook URL";
  if (status === 404) return ": nothing was found there. Check the address for typos, and that the webhook wasn't deleted";
  if (status >= 300 && status < 400) return ": it redirects, and redirects aren't followed. Use the address it redirects to";
  return "";
}

/** Errors that the same message and settings would only meet again. */
const FINAL = new Set(["invalid_request", "sign_in_refused", "refused"]);

async function sendEmail(api: Api<Settings>, message: Email, timeoutMs: number): Promise<Attempt> {
  try {
    await api.email.send({ ...message, signal: AbortSignal.timeout(timeoutMs) });
    return { ok: true };
  } catch (e) {
    const code = isApitorrentError(e) ? e.code : "";
    const what = code === "sign_in_refused" ? "sign-in was refused. Check the username and password, and whether it needs an app password: " : "";
    return {
      ok: false,
      problem: `${message.server}: ${what}${safeText(e, api.settings.get())}`,
      again: !FINAL.has(code) && !isNotCapable(e),
    };
  }
}

export async function send(api: Api<Settings>, out: Outgoing, timeoutMs: number): Promise<Attempt> {
  if ("email" in out) return await sendEmail(api, out.email, timeoutMs);
  const host = URL.parse(out.url)?.host ?? "the address";
  const headers: Record<string, string> = { "content-type": "application/json" };
  if (out.authorization) headers.authorization = out.authorization;
  let r: Response;
  try {
    r = await fetch(out.url, {
      method: "POST",
      headers,
      body: JSON.stringify(out.body),
      // A redirect could carry the message, and its key, somewhere else.
      redirect: "manual",
      signal: AbortSignal.timeout(timeoutMs),
    });
  } catch (e) {
    return { ok: false, problem: `${host}: ${safeText(e, api.settings.get())}`, again: !isNotCapable(e) };
  }
  if (r.ok) return { ok: true };
  // Without the answer's body: it may repeat what was sent.
  return {
    ok: false,
    problem: `${host} answered ${r.status}${hint(r.status)}`,
    again: r.status === 408 || r.status === 429 || r.status >= 500,
    waitMs: r.status === 429 ? retryAfter(r) : undefined,
  };
}
