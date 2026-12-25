import { readFileSync } from "node:fs";

import { describe, expect, it } from "vitest";

const read = (path: string) => readFileSync(path, "utf8");
const css = read("src/styles/globals.css");

const tokens = new Map(
  [...css.matchAll(/--([\w-]+): light-dark\((#[0-9a-f]{6}), (#[0-9a-f]{6})\);/g)].map(
    ([, name, light, dark]) => [name!, { light: light!, dark: dark! }],
  ),
);

function luminance(hex: string) {
  const [r, g, b] = [1, 3, 5].map((at) => {
    const c = parseInt(hex.slice(at, at + 2), 16) / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r! + 0.7152 * g! + 0.0722 * b!;
}

function contrast(a: string, b: string) {
  const [high, low] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (high! + 0.05) / (low! + 0.05);
}

it("contains the token block of DESIGN.md unchanged", () => {
  const block = /## Tokens in CSS[\s\S]*?```css\n([\s\S]*?)```/.exec(read("../DESIGN.md"))![1]!;

  expect(css).toContain(block.replace('@import "tailwindcss";\n', "").trim());
});

describe.each(["light", "dark"] as const)("%s theme contrast", (theme) => {
  const ratio = (a: string, b: string) => contrast(tokens.get(a)![theme], tokens.get(b)![theme]);
  const surfaces = ["background", "panel", "card", "hover"];
  const text = ["foreground", "muted-foreground", "status-success", "status-running", "status-failed", "status-waiting"];

  it.each(text.flatMap((t) => surfaces.map((s) => [t, s])))("%s on %s is readable", (t, s) => {
    expect(ratio(t!, s!)).toBeGreaterThanOrEqual(4.5);
  });

  it.each(["primary", "primary-hover"])("text on %s is readable", (fill) => {
    expect(ratio("primary-foreground", fill)).toBeGreaterThanOrEqual(4.5);
  });

  it.each(["input", "edge", "ring"].flatMap((t) => ["background", "panel", "card"].map((s) => [t, s])))(
    "%s is visible on %s",
    (t, s) => {
      expect(ratio(t!, s!)).toBeGreaterThanOrEqual(3);
    },
  );
});
