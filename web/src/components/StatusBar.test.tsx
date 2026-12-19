import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import { PortStatusButton } from "./StatusBar";

describe("PortStatusButton", () => {
  test("the status is the button that opens the check menu", () => {
    const html = renderToStaticMarkup(<PortStatusButton text="open" tone="ok" checking={null} onCheck={() => {}} />);
    expect(html).toContain("reach-ok");
    expect(html).toContain('aria-haspopup="menu"');
    expect(html).toContain('aria-label="Peer port open. Check it with a public service"');
    expect(html).toContain(">open</button>");
    expect(html).not.toContain("disabled");
  });

  test("says which service it's asking, and can't be pressed again meanwhile", () => {
    const html = renderToStaticMarkup(
      <PortStatusButton text="closed" tone="warn" checking="ifconfig" onCheck={() => {}} />,
    );
    expect(html).toContain("checking with ifconfig.co…");
    expect(html).toContain("disabled");
    expect(html).toContain("reach-muted");
    expect(html).not.toContain("reach-warn");
  });
});
