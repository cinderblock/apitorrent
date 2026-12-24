import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { NewsServer } from "../api/generated/NewsServer";
import { NewsServersView } from "./NewsServersCard";
import { NEW_NEWS_SERVER, needsPassword, newsServerDraft, withTls } from "./newsServers";

const saved = (over: Partial<NewsServer> = {}): NewsServer => ({
  id: "a1",
  host: "news.example.com",
  port: 563,
  tls: true,
  username: "joe",
  passwordSet: true,
  connections: 20,
  priority: 0,
  enabled: true,
  problem: null,
  ...over,
});

describe("a news server's settings", () => {
  test("a saved password goes to no other server, and never unencrypted", () => {
    const now = saved();
    const draft = newsServerDraft(now);
    expect(needsPassword(now, { ...draft, connections: 5, host: "News.Example.com" })).toBe(false);
    expect(needsPassword(now, { ...draft, host: "other.example.com" })).toBe(true);
    expect(needsPassword(now, { ...draft, port: 443 })).toBe(true);
    expect(needsPassword(now, { ...draft, tls: false })).toBe(true);
    expect(needsPassword(now, { ...draft, tls: false, username: "" })).toBe(false);
    expect(needsPassword(saved({ passwordSet: false }), { ...draft, port: 443 })).toBe(false);
  });

  test("the usual port follows encryption, and one that was chosen stays", () => {
    expect(withTls(NEW_NEWS_SERVER, false)).toEqual({ tls: false, port: 119 });
    expect(withTls({ ...NEW_NEWS_SERVER, tls: false, port: 119 }, true)).toEqual({ tls: true, port: 563 });
    expect(withTls({ ...NEW_NEWS_SERVER, port: 443 }, false)).toEqual({ tls: false, port: 443 });
  });

  const show = (servers: NewsServer[], editing: string | null = null) =>
    renderToStaticMarkup(
      <NewsServersView servers={servers} editing={editing} removing={null} busy={false} error={null} onEdit={() => {}} onRemoving={() => {}} onRemove={() => {}} onSave={() => {}} />,
    );

  test("the list tells what is wrong with a server, unless it is off", () => {
    const problem = "news.example.com refused the login";
    expect(show([saved({ problem })])).toContain(problem);
    expect(show([saved({ problem, enabled: false })])).not.toContain(problem);
    expect(show([saved({ host: "2001:db8::1" })])).toContain("[2001:db8::1]:563");
  });

  test("a new one can't be saved without a name", () => {
    const saveOff = /<button(?=[^>]*class="primary")(?=[^>]*disabled)/;
    expect(show([], "new")).toMatch(saveOff);
    expect(show([saved()], "a1")).not.toMatch(saveOff);
  });
});
