import { describe, expect, test } from "bun:test";

import {
  describeCapabilities,
  emptyValue,
  generateToken,
  labelFor,
  parseNumber,
  editListSecret,
  secretNames,
  toRequest,
  type JsonSchema,
} from "./settingsSchema";

const schema: JsonSchema = {
  type: "object",
  properties: {
    token: { type: "string", writeOnly: true },
    interval: { type: "integer", default: 15 },
    mode: { type: "string", enum: ["lts", "all"] },
    label: { type: "string" },
    feeds: {
      type: "array",
      items: {
        type: "object",
        required: ["url"],
        properties: {
          url: { type: "string", format: "uri" },
          enabled: { type: "boolean", default: true },
          name: { type: "string" },
        },
      },
    },
  },
};

describe("settings forms", () => {
  test("labels", () => {
    expect(labelFor("intervalMinutes", { type: "integer" })).toBe("Interval minutes");
    expect(labelFor("x", { type: "string", title: "Feed URL" })).toBe("Feed URL");
  });

  test("new array items start from defaults", () => {
    expect(emptyValue(schema.properties!.feeds!.items!)).toEqual({ url: "", enabled: true, name: "" });
    expect(emptyValue(schema.properties!.mode!)).toBe("lts");
    expect(emptyValue({ type: "integer" })).toBeUndefined();
  });

  test("saving drops empty optional strings and handles secrets", () => {
    expect(secretNames(schema)).toEqual(["token"]);
    const values = {
      interval: 20,
      label: "",
      mode: "all",
      feeds: [{ url: "", enabled: true, name: "" }],
      token: "should not be sent as-is",
    };
    expect(toRequest(schema, values, { token: { kind: "keep" } })).toEqual({
      interval: 20,
      mode: "all",
      // A required string stays, empty, so the server can say it's missing.
      feeds: [{ url: "", enabled: true }],
    });
    expect(toRequest(schema, values, { token: { kind: "set", value: "s3cret" } }).token).toBe("s3cret");
    expect(toRequest(schema, values, { token: { kind: "clear" } }).token).toBeNull();
  });

  test("numbers", () => {
    expect(parseNumber("", true)).toBeUndefined();
    expect(parseNumber("12.7", true)).toBe(12);
    expect(parseNumber("12.7", false)).toBe(12.7);
    expect(parseNumber("x", false)).toBeUndefined();
  });
});

test("a route the plugin authenticates says so", () => {
  expect(
    describeCapabilities({
      network: [],
      networkFromSettings: [],
      localNetworkFromSettings: [],
      smtpFromSettings: [],
      api: ["tokens:verify"],
      routes: [{ path: "/api/v2/*", methods: ["POST"], auth: "plugin" }],
      kv: false,
      schedule: false,
      roles: ["api-compat"],
    }),
  ).toEqual([
    "check the apitorrent API tokens its clients sign in with, and learn whose they are",
    "serve POST /api/v2/* under its API path to clients that haven't signed in to apitorrent (it checks their credentials itself, and may set cookies there)",
    "act as another client's API (compatibility layer)",
  ]);
});

test("capabilities in words", () => {
  expect(
    describeCapabilities({
      network: ["changelogs.ubuntu.com", "http://127.0.0.1:8080"],
      networkFromSettings: ["feeds[].url"],
      localNetworkFromSettings: [],
      smtpFromSettings: ["emailServer"],
      api: ["torrents:add"],
      routes: [{ path: "/status", methods: ["GET"] }],
      kv: true,
      schedule: false,
      roles: ["source"],
    }),
  ).toEqual([
    "connect to https://changelogs.ubuntu.com",
    "connect to http://127.0.0.1:8080",
    "connect to the hosts you enter in its `feeds[].url` setting",
    "send encrypted email through the mail server you enter in its `emailServer` setting",
    "add torrents and magnet links",
    "serve GET /status under its API path",
    "store its own data",
    "act as a release source",
  ]);
});

test("generated tokens are long, URL-safe and different each time", () => {
  const a = generateToken();
  expect(a).toMatch(/^[A-Za-z0-9_-]{43}$/);
  expect(generateToken()).not.toBe(a);
});

test("a secret in a list is kept by its handle, replaced, or cleared", () => {
  const list: JsonSchema = {
    type: "object",
    properties: {
      servers: { type: "array", items: { type: "object", properties: { key: { type: "string", writeOnly: true } } } },
    },
  };
  const sent = (key: unknown) => (toRequest(list, { servers: [{ key }] }, {}).servers as unknown[])[0];
  const saved = { secret: "h" };
  expect(sent(saved)).toEqual({ key: { secret: "h" } });
  const typed = editListSecret(saved, { kind: "set", value: "new" });
  expect(sent(typed)).toEqual({ key: "new" });
  expect(sent(editListSecret(saved, { kind: "clear" }))).toEqual({ key: null });
  // Emptying the field again keeps the saved one.
  expect(sent(editListSecret(typed, { kind: "keep" }))).toEqual({ key: { secret: "h" } });
  expect(sent(editListSecret(undefined, { kind: "set", value: "first" }))).toEqual({ key: "first" });
  expect(sent(editListSecret("fir", { kind: "keep" }))).toEqual({});
});

test("reaching the local network is said", () => {
  const said = describeCapabilities({
    network: [],
    networkFromSettings: [],
    localNetworkFromSettings: ["endpoints[].url"],
    smtpFromSettings: [],
    api: [],
    routes: [],
    kv: false,
    schedule: false,
    roles: ["search"],
  });
  expect(said.join("\n")).toMatch(/your own network too[\s\S]*searches/);
});
