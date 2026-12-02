import assert from "node:assert/strict";
import { test } from "node:test";

import { normalizeMathExpr, tokenizeChatMath } from "../src/ui/chat_math.ts";

test("normalizeMathExpr converts casual 'over' shorthand into TeX \\over", () => {
  assert.equal(normalizeMathExpr("5 over 2"), "5 \\over 2");
  assert.equal(normalizeMathExpr("over"), "\\over");
  assert.equal(normalizeMathExpr("a+b over c+d"), "a+b \\over c+d");
});

test("normalizeMathExpr preserves escaped TeX commands and English words", () => {
  assert.equal(normalizeMathExpr("5 \\over 2"), "5 \\over 2");
  assert.equal(normalizeMathExpr("\\overline{x} + \\overset{!}{=}"), "\\overline{x} + \\overset{!}{=}");
  assert.equal(normalizeMathExpr("cover + moreover"), "cover + moreover");
});

test("tokenizeChatMath parses inline $, display $$, \\(...\\), and \\[...\\]", () => {
  assert.deepEqual(tokenizeChatMath("Try $5 over 2$ now!"), [
    { kind: "text", content: "Try ", displayMode: false },
    { kind: "math", content: "5 over 2", displayMode: false },
    { kind: "text", content: " now!", displayMode: false },
  ]);

  assert.deepEqual(tokenizeChatMath("$$E = mc^2$$"), [
    { kind: "math", content: "E = mc^2", displayMode: true },
  ]);

  assert.deepEqual(tokenizeChatMath("Inline \\(x^2\\) and block \\[\\frac{1}{2}\\]"), [
    { kind: "text", content: "Inline ", displayMode: false },
    { kind: "math", content: "x^2", displayMode: false },
    { kind: "text", content: " and block ", displayMode: false },
    { kind: "math", content: "\\frac{1}{2}", displayMode: true },
  ]);
});

test("tokenizeChatMath avoids false positives on currency amounts", () => {
  assert.deepEqual(tokenizeChatMath("Costs between $5 and $10 today"), [
    { kind: "text", content: "Costs between $5 and $10 today", displayMode: false },
  ]);
});
