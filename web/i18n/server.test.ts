import { describe, expect, test } from "bun:test";

import { hasWords, helpParagraphs, literal, parse, serialize, templates } from "./server";

describe("the texts in Rust source", () => {
  test("a literal reads as Rust reads it", () => {
    expect(literal(String.raw`"a \"b\" \\ \n\u{201c}"`, 0).text).toBe('a "b" \\ \n“');
    expect(literal('"one \\\n      line"', 0).text).toBe("one line");
  });

  test("templates are found, but not those of tests or comments", () => {
    const source = `
// text!("in a comment")
fn a() { text!("can't read {path}", path = p; e); text!("{a}: {b}", a, b);
  text!(
    "at most {most} \\
     tags", most) }
mod tests { fn b() { text!("in a test") } }
`;
    expect(templates(source)).toEqual(["can't read {path}", "at most {most} tags"]);
  });

  test("the command line's help is found by paragraph", () => {
    const source = `
const AFTER_HELP: &str = "\\
Name it by \\
its id:

  apitorrent list";
// Not shown.
struct A {
    /// One that goes
    /// on. Default: none.
    ///
    /// And more.
    #[arg(long)]
    a: bool,
}
#[cfg(test)]
/// A test.
mod tests {}
`;
    expect(helpParagraphs(source)).toEqual(["One that goes on. Default: none.", "And more.", "Name it by its id:"]);
  });

  test("placeholders alone aren't words", () => {
    expect(hasWords("{title}: {why}")).toBe(false);
    expect(hasWords("{n} KiB/s")).toBe(true);
  });

  test("a catalog survives being written and read", () => {
    const m = { message: 'say "{name}"\n\\ now', translation: "„{name}“\tsagen", files: ["crates/a/src/b.rs"], comments: [] };
    const [[id, back]] = Object.entries(parse(serialize("de", { "server:x": m }))) as [[string, typeof m]];
    expect(id).toStartWith("server:");
    expect(back).toEqual(m);
  });
});
