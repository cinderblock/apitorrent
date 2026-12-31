import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { MediaAddress } from "../api/generated/MediaAddress";
import type { TlsStatus } from "../api/generated/TlsStatus";
import { TvBoxForm, TvBoxMade } from "./TvBoxDialog";
import { NEW_TV_BOX, codeOf, reachable, tvBoxConfig, tvBoxProblem, type TvBoxDraft } from "./tvBox";

const at = (url: string, more: Partial<MediaAddress> = {}): MediaAddress => ({ url, priority: null, transport: null, proxy: null, ...more });
const draft = (patch: Partial<TvBoxDraft> = {}): TvBoxDraft => ({ ...NEW_TV_BOX, addresses: [at("https://seedbox.example.org")], ...patch });

/** Everything set, as crates/apitorrent-dlnad reads it in a test of its own. */
const ALL = draft({
  name: 'The "Den"',
  maxSize: 100,
  addresses: [at("https://seedbox.example.org "), at("https://relay.example.org/torrents", { priority: 1, transport: "udp" }), at("https://seedbox.example.org", { proxy: "socks5h://me:p%40ss@127.0.0.1:1080" }), at(" ")],
  pairingCode: " ABCD-EFGH-IJKL-MNOP-QRST ",
  interfaces: ["eth0", "Wi-Fi 2"],
  port: 8800,
  minFree: 20,
  folder: "D:\\Films",
});

describe("the config file", () => {
  test("has all that was set, as the program reads it", async () => {
    const fixture = await Bun.file(new URL("../../../crates/apitorrent-dlnad/tests/from-the-web-ui.yml", import.meta.url)).text();
    expect(tvBoxConfig(ALL, "apt_secret")).toBe(fixture.replaceAll("\r\n", "\n"));
  });

  test("leaves out what is usual", () => {
    const parse = (d: TvBoxDraft) => Bun.YAML.parse(tvBoxConfig(d, "apt_secret"));
    expect(parse(draft())).toEqual({
      upstream: { urls: ["https://seedbox.example.org"], token: "apt_secret" },
      tv: { interfaces: ["auto"] },
      cache: { "max-size": "50 GiB" },
    });
    expect(parse(draft({ copies: false, folder: "/srv" }))).not.toHaveProperty("cache");
    const relay = "https://relay.example.org";
    expect(parse(draft({ addresses: [at(relay, { priority: 2 }), at(relay, { transport: "tcp" })] }))).toHaveProperty("upstream.urls", [
      { url: relay, priority: 2 },
      { url: relay, transport: "tcp" },
    ]);
    // Without a limit there would be no copies at all.
    expect(parse(draft({ maxSize: 0 }))).toHaveProperty("cache", { "min-free-space": "5 GiB" });
  });
});

describe("what is filled in", () => {
  test("the page's address, if another computer could use it", () => {
    expect(reachable("https://seedbox.example.org")).toBe("https://seedbox.example.org");
    expect(reachable("https://example.org/torrents/")).toBe("https://example.org/torrents");
    for (const own of ["http://seedbox.example.org", "https://localhost:8742", "https://127.0.0.1:8742", "https://[::1]:8742", "tauri://localhost", ""]) {
      expect(reachable(own)).toBe("");
    }
  });

  test("the pairing code, for a certificate the server made itself", () => {
    const tls = (source: "selfSigned" | "acme", enabled = true): TlsStatus => ({
      enabled,
      certificate: { source, spkiSha256: "", pairingCode: "ABCD", notBeforeMs: 0, notAfterMs: 0, dnsNames: [], ipAddresses: [] },
      acme: null,
    });
    expect(codeOf(tls("selfSigned"))).toBe("ABCD");
    expect(codeOf(tls("acme"))).toBe("");
    expect(codeOf(tls("selfSigned", false))).toBe("");
    expect(codeOf(null)).toBe("");
  });
});

test("what the program would refuse is said first", () => {
  const said = (...addresses: MediaAddress[]) => tvBoxProblem(draft({ addresses }));
  const own = "https://seedbox.example.org";
  expect(tvBoxProblem(ALL)).toBeNull();
  expect(said(at(""))).toBeNull();
  expect(said(at("seedbox.example.org"))).toContain("https://");
  expect(said(at(own), at("http://relay.example.org"))).toContain("http://relay.example.org");
  expect(said(at("https://"))).not.toBeNull();
  // Twice is only for TCP and UDP.
  expect(said(at(own), at(`${own}/`))).toContain("more than once");
  expect(said(at(own), at(own, { transport: "udp" }))).toContain("more than once");
  expect(said(at(own, { transport: "tcp" }), at(own, { transport: "udp" }))).toBeNull();
  // Or with and without a proxy, which has to be one.
  const through = (proxy: string) => at(own, { proxy });
  expect(said(at(own), through("system"), through("socks5h://127.0.0.1:1080"), through(" http://me:pw@proxy.example:3128/"))).toBeNull();
  expect(said(through("system"), through("system"))).toContain("more than once");
  for (const bad of ["", "127.0.0.1:1080", "localhost:1080", "https://proxy.example", "ssh://me@seedbox.example.org", "http://proxy.example/path"]) {
    expect(said(through(bad))).toContain("socks5h://127.0.0.1:1080");
  }
  const many = (n: number) => Array.from({ length: n }, (_, i) => at(`https://r${i}.example.org`));
  expect(said(...many(8))).toBeNull();
  expect(said(...many(9))).toContain("at most 8");
});

describe("the dialog", () => {
  const form = (patch: Partial<Parameters<typeof TvBoxForm>[0]> = {}) =>
    renderToStaticMarkup(
      <TvBoxForm draft={draft()} set={() => {}} space={null} nothing={false} selfSigned={false} busy={false} error={null} onSubmit={() => {}} onClose={() => {}} {...patch} />,
    );

  test("says when nothing is shared, and from which space", () => {
    expect(form()).not.toContain("Nothing is shared yet");
    const html = form({ nothing: true, space: "Family" });
    expect(html).toContain("Nothing is shared yet");
    expect(html).toContain("Family");
  });

  test("makes nothing without an address", () => {
    expect(form()).not.toContain("disabled");
    expect(form({ draft: draft({ addresses: [at(" ")] }) })).toContain("disabled");
  });

  test("asks which address goes first when there are several", () => {
    expect(form()).not.toContain("Priority");
    expect(form()).not.toContain("Remove");
    expect(form()).toContain("Large files");
    const html = form({ draft: ALL });
    expect(html).toContain("Lower priority numbers");
    expect(html).toContain("Remove https://relay.example.org/torrents");
    expect(html).toMatch(/aria-checked="true"[^>]*>UDP</);
    // None is special, so none is without a way to take it out.
    expect(html).toMatch(/Remove https:\/\/seedbox\.example\.org/);
  });

  test("asks for a pairing code only when the server made its certificate itself", () => {
    expect(form()).not.toContain("tvb-code");
    expect(form({ selfSigned: true })).toContain("tvb-code");
  });

  test("ends with how to install it, and never shows the token", () => {
    const html = renderToStaticMarkup(<TvBoxMade port={8800} busy={false} error={null} onSave={() => {}} onClose={() => {}} />);
    expect(html).toContain("sudo sh install-dlnad.sh");
    expect(html).toContain("/releases/latest/download/install-dlnad.sh");
    expect(html).toContain("TCP port 8800");
  });
});
