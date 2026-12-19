import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import { sendsTests } from "./api";
import { SchemaForm } from "./SchemaForm";
import type { JsonSchema } from "./settingsSchema";

test("fields are in the plugin's order, secrets among them, and a secret's value is never there", () => {
  const schema: JsonSchema = {
    type: "object",
    properties: {
      onFinished: { type: "boolean", title: "When it finishes" },
      key: { type: "string", title: "Key", writeOnly: true },
      server: { type: "string", title: "Server" },
    },
  };
  const html = renderToStaticMarkup(
    <SchemaForm
      schema={schema}
      values={{ onFinished: true, server: "https://ntfy.example" }}
      onChange={() => {}}
      secrets={{ key: { kind: "keep" } }}
      secretsSet={["key"]}
      onSecret={() => {}}
    />,
  );
  const at = ["When it finishes", "Key", "Server"].map((label) => html.indexOf(label));
  expect(at).not.toContain(-1);
  expect(at).toEqual(at.toSorted((a, b) => a - b));
  expect(html.match(/type="password"/g)).toHaveLength(1);
  expect(html).toContain("Leave empty to keep the current value");
});

test("a plugin that serves POST /test can send one", () => {
  type Plugin = Parameters<typeof sendsTests>[0];
  const plugin = (path: string, method: string) => ({ granted: { routes: [{ path, methods: [method] }] } }) as unknown as Plugin;
  expect(sendsTests(plugin("/test", "POST"))).toBe(true);
  expect(sendsTests(plugin("/test", "GET"))).toBe(false);
  expect(sendsTests(plugin("/add", "POST"))).toBe(false);
});
