/** The services a message can go to, and what each wants to receive. */

import { isApitorrentError, isNotCapable, type Api, type Email } from "@apitorrent/plugin-sdk";

import { clipBytes, clipChars, compose, errorOf, MAX_NAME, oneLine, withoutAddresses, type Notice } from "./message";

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
  telegramBotToken?: string;
  telegramChatId?: string;
  slackWebhookUrl?: string;
  pushoverUserKey?: string;
  pushoverToken?: string;
  gotifyServer?: string;
  gotifyToken?: string;
  discordWebhookUrl?: string;
  webhookUrl?: string;
  webhookAuthorization?: string;
}

export interface WebRequest {
  url: string;
  authorization?: string;
  body: unknown;
  /** What the service's own refusals mean, by status, where that isn't plain. */
  hints?: Record<number, string>;
  /** Its 429 means a quota that is used up, not "slow down". */
  quota?: boolean;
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
/** Telegram takes 4,096 characters, title included. */
const TELEGRAM_MAX_CHARS = 4000;
/** Slack takes 3,000 characters in a section. */
const SLACK_MAX_CHARS = 2900;
/** Pushover takes 1,024 characters. */
const PUSHOVER_MAX_CHARS = 1000;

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

/** Text without `@name` that would ping someone in a group: a mark nobody sees comes between. */
export const telegramText = (text: string) => text.replaceAll("@", "@\u2060");
/** Text without Slack's own `<…>` and `&…;` codes, which mention people and make links. */
export const slackText = (text: string) =>
  text.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");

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

const telegram: Service = {
  name: "Telegram",
  each: false,
  outgoing(s, notices) {
    const token = s.telegramBotToken?.trim();
    const chat = s.telegramChatId?.trim();
    if (!token || !chat) return null;
    const { title, lines } = compose(notices);
    return {
      // The bot API takes the token nowhere else. No parse mode: the text is only text.
      url: `https://api.telegram.org/bot${token.replace(/[^\w:-]/g, encodeURIComponent)}/sendMessage`,
      body: {
        chat_id: chat,
        text: clipChars(`${title}\n${telegramText(lines.join("\n"))}`, TELEGRAM_MAX_CHARS),
        link_preview_options: { is_disabled: true },
      },
      hints: {
        400: "the chat wasn't found. Check the chat ID, and send the bot a message first, or add it to the group",
        401: "the bot token wasn't accepted. Check it for typos",
        403: "the bot can't write to that chat. Send it a message first, or add it to the group or channel",
        404: "the bot token wasn't accepted. Check it for typos",
      },
    };
  },
};

const slack: Service = {
  name: "Slack",
  each: false,
  outgoing(s, notices) {
    const url = s.slackWebhookUrl?.trim();
    if (!url) return null;
    const { title, lines } = compose(notices);
    const text = clipChars(lines.join("\n"), SLACK_MAX_CHARS);
    return {
      url,
      body: {
        // For notifications, which don't show blocks.
        text: slackText(`${title}: ${text}`),
        blocks: [
          { type: "header", text: { type: "plain_text", text: title, emoji: false } },
          { type: "section", text: { type: "plain_text", text, emoji: false } },
        ],
      },
      hints: {
        403: "the webhook wasn't accepted. Check its URL, and that the app is still installed",
        404: "the webhook or its channel is gone. Add a new webhook in the Slack app's settings",
        410: "the webhook's channel was archived. Add a webhook for another channel",
      },
    };
  },
};

const pushover: Service = {
  name: "Pushover",
  each: false,
  outgoing(s, notices) {
    const user = s.pushoverUserKey?.trim();
    const token = s.pushoverToken?.trim();
    if (!user || !token) return null;
    const { title, lines } = compose(notices);
    return {
      url: "https://api.pushover.net/1/messages.json",
      body: {
        token,
        user,
        title,
        message: clipChars(lines.join("\n"), PUSHOVER_MAX_CHARS),
        // High priority sounds in quiet hours too.
        priority: foremost(notices) === "error" ? 1 : 0,
        timestamp: Math.floor(notices.at(-1)!.time / 1000),
      },
      hints: {
        400: "the user key or the API token wasn't accepted. Check both for typos",
        429: "the application has sent all the messages it may this month",
      },
      quota: true,
    };
  },
};

const gotify: Service = {
  name: "Gotify",
  each: false,
  outgoing(s, notices) {
    const server = s.gotifyServer?.trim();
    const token = s.gotifyToken?.trim();
    if (!server || !token) return null;
    const { title, lines } = compose(notices);
    const wrong = "the app token wasn't accepted. Take one from Apps, not from Clients";
    return {
      url: `${server.replace(/\/+$/, "")}/message`,
      authorization: `Bearer ${token}`,
      body: {
        title,
        message: lines.join("\n"),
        // The app makes a sound from 4 on, and pops up from 8 on.
        priority: foremost(notices) === "error" ? 8 : 5,
      },
      hints: { 401: wrong, 403: wrong },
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
    // An inbox shows subjects, so a single torrent's or file's name is in it.
    const about = notices.length === 1 ? (notices[0]!.file ?? notices[0]!.torrent) : null;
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
        subject: about ? `${title}: ${oneLine(about.name, MAX_NAME)}` : title,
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
    const f = notice.file;
    const error = errorOf(notice);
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
          error: error === null ? null : withoutAddresses(error),
        },
        // For a file from a link, and then `torrent` is null.
        file: f
          ? {
              id: f.id,
              name: f.name,
              host: f.host,
              size: f.size,
              label: f.label,
              tags: f.tags,
              savePath: f.savePath,
              error: error === null ? null : withoutAddresses(error),
            }
          : null,
      },
    };
  },
};

export const SERVICES: readonly Service[] = [ntfy, email, telegram, slack, pushover, gotify, discord, webhook];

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
    settings.telegramBotToken,
    settings.slackWebhookUrl,
    settings.pushoverUserKey,
    settings.pushoverToken,
    settings.gotifyToken,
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
  const own = out.hints?.[r.status];
  return {
    ok: false,
    problem: `${host} answered ${r.status}${own ? `: ${own}` : hint(r.status)}`,
    again: r.status === 408 || (r.status === 429 && !out.quota) || r.status >= 500,
    waitMs: r.status === 429 ? retryAfter(r) : undefined,
  };
}
