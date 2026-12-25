import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";

import { said, splitDetail } from "./said";

const D = "\u2063";

describe("what the server says", () => {
  test("its detail is apart from the sentence", () => {
    expect(splitDetail(`Datei nicht lesbar: ${D}EACCES`)).toEqual({ sentence: "Datei nicht lesbar", detail: "EACCES" });
    expect(splitDetail(`无法读取：${D}EACCES`)).toEqual({ sentence: "无法读取", detail: "EACCES" });
  });

  test("text without a mark stays whole", () => {
    expect(splitDetail("can't read it: EACCES")).toEqual({ sentence: "can't read it: EACCES", detail: null });
    expect(said("plain")).toBe("plain");
  });

  test("an isolate around both is closed in both", () => {
    const { sentence, detail } = splitDetail(`خطأ \u2068تعذّرت القراءة: ${D}EACCES\u2069`);
    expect(sentence).toBe("خطأ \u2068تعذّرت القراءة\u2069");
    expect(detail).toBe("EACCES");
  });

  test("the detail is shown smaller, once", () => {
    expect(renderToStaticMarkup(<>{said(`Nicht lesbar: ${D}EIO`)}</>)).toBe('Nicht lesbar<small class="said-detail" dir="auto">EIO</small>');
  });
});
