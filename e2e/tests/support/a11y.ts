import type { Page } from "@playwright/test";

export interface A11yViolation {
  id: string;
  message: string;
  target: string;
}

/**
 * A self-contained accessibility audit: landmarks, headings, accessible names,
 * labels, duplicate ids, images, and WCAG AA color contrast of visible text.
 * Runs inside the page so computed styles and layout are real.
 */
export async function auditA11y(page: Page): Promise<A11yViolation[]> {
  return await page.evaluate(() => {
    const violations: { id: string; message: string; target: string }[] = [];
    const add = (id: string, message: string, target: string) => {
      violations.push({ id, message, target: target.slice(0, 180).replace(/\s+/g, " ") });
    };
    const describe = (el: Element) => {
      const tag = el.tagName.toLowerCase();
      const id = el.id ? `#${el.id}` : "";
      const aria = el.getAttribute("aria-label");
      const text = (el.textContent ?? "").trim().replace(/\s+/g, " ").slice(0, 50);
      return `${tag}${id}${aria ? `[aria-label="${aria}"]` : ""}${text ? ` "${text}"` : ""} <${el.outerHTML.slice(0, 100).replace(/\s+/g, " ")}>`;
    };
    const hiddenByAncestor = (el: Element) =>
      Boolean(el.closest('[hidden], [aria-hidden="true"], [inert]'));
    const isVisible = (el: Element) => {
      if (hiddenByAncestor(el)) return false;
      const style = getComputedStyle(el);
      if (style.display === "none" || style.visibility === "hidden" || style.visibility === "collapse")
        return false;
      const rect = el.getBoundingClientRect();
      return rect.width > 0 && rect.height > 0;
    };
    const isSrOnly = (el: Element) =>
      Boolean(el.closest(".sr-only, .visually-hidden, .hp")) ||
      (() => {
        const style = getComputedStyle(el);
        return (
          style.clipPath !== "none" &&
          (style.position === "absolute" || style.position === "fixed") &&
          style.width === "1px"
        );
      })();

    // Document basics.
    if (!document.title || !document.title.trim()) add("document-title", "The page has no title.", "<title>");
    if (!document.documentElement.lang) add("html-lang", "The html element has no lang attribute.", "<html>");
    if (!document.querySelector("main")) add("landmark-main", "The page has no main landmark.", "document");

    for (const img of document.querySelectorAll("img")) {
      if (!isVisible(img)) continue;
      if (!img.hasAttribute("alt")) add("image-alt", "Image has no alt attribute.", describe(img));
    }

    // Headings: at least one, and no skipped levels among visible headings.
    const headings = [...document.querySelectorAll("h1, h2, h3, h4, h5, h6")].filter((el) => {
      if (hiddenByAncestor(el)) return false;
      const style = getComputedStyle(el);
      return style.display !== "none" && style.visibility !== "hidden";
    });
    if (headings.length === 0) add("heading-one", "The page has no headings.", "document");
    let previous = 0;
    for (const heading of headings) {
      const level = Number(heading.tagName.slice(1));
      if (previous > 0 && level > previous + 1) {
        add(
          "heading-order",
          `Heading level jumps from h${previous} to h${level}.`,
          describe(heading),
        );
      }
      previous = level;
    }
    if (headings.length > 0 && headings[0]!.tagName !== "H1") {
      // The first heading should be the page h1; record it unless a dialog/portal heading precedes it.
      if (!headings[0]!.closest("[role=dialog], [data-radix-popper-content-wrapper]")) {
        add("page-h1", `The first heading is ${headings[0]!.tagName}, not H1.`, describe(headings[0]!));
      }
    }

    // Duplicate ids.
    const seenIds = new Map<string, Element[]>();
    for (const el of document.querySelectorAll("[id]")) {
      const id = el.id;
      if (!id) continue;
      const list = seenIds.get(id) ?? [];
      list.push(el);
      seenIds.set(id, list);
    }
    for (const [id, elements] of seenIds) {
      if (elements.length > 1) {
        add("duplicate-id", `The id "${id}" appears ${elements.length} times.`, describe(elements[0]!));
      }
    }

    const labelFor = (el: Element): string => {
      const aria = el.getAttribute("aria-label")?.trim();
      if (aria) return aria;
      const labelledby = el.getAttribute("aria-labelledby");
      if (labelledby) {
        const text = labelledby
          .split(/\s+/)
          .map((id) => document.getElementById(id)?.textContent?.trim() ?? "")
          .filter(Boolean)
          .join(" ")
          .trim();
        if (text) return text;
      }
      const labels = (el as HTMLInputElement).labels;
      if (labels && labels.length > 0) {
        const text = [...labels]
          .map((label) => label.textContent?.trim() ?? "")
          .filter(Boolean)
          .join(" ")
          .trim();
        if (text) return text;
      }
      if (el.id) {
        const forLabels = [...document.querySelectorAll(`label[for="${CSS.escape(el.id)}"]`)]
          .map((label) => label.textContent?.trim() ?? "")
          .filter(Boolean)
          .join(" ")
          .trim();
        if (forLabels) return forLabels;
      }
      if (el instanceof HTMLInputElement && ["button", "submit", "reset"].includes(el.type)) {
        if (el.value.trim()) return el.value.trim();
      }
      const text = (el.textContent ?? "").trim();
      if (text) return text;
      const alt = el.querySelector("img[alt]")?.getAttribute("alt")?.trim();
      if (alt) return alt;
      const title = el.getAttribute("title")?.trim();
      return title ?? "";
    };

    const interactiveSelector = [
      "a[href]",
      "area[href]",
      "button",
      "input:not([type=hidden])",
      "select",
      "textarea",
      "summary",
      '[contenteditable]:not([contenteditable="false"])',
      '[role="button"]',
      '[role="link"]',
      '[role="tab"]',
      '[role="radio"]',
      '[role="checkbox"]',
      '[role="switch"]',
      '[role="combobox"]',
      '[role="menuitem"]',
      '[role="option"]',
      '[role="slider"]',
      '[role="spinbutton"]',
      '[role="textbox"]',
      '[tabindex]:not([tabindex="-1"])',
    ].join(", ");

    for (const el of document.querySelectorAll(interactiveSelector)) {
      if (!isVisible(el)) continue;
      if (el.closest(".hp")) continue;
      if (el.getAttribute("aria-hidden") === "true") continue;
      if (el.matches("input[type=hidden]")) continue;
      // A focusable window splitter exposes role=separator with aria-valuenow/min/max.
      // Its value is its name-like information; automated rules accept it this way.
      if (
        el.getAttribute("role") === "separator" &&
        (el.hasAttribute("aria-valuenow") || el.hasAttribute("aria-valuetext"))
      ) {
        continue;
      }
      if (el.closest("[role=log] .bubble") && !el.matches("button, a, input, select, textarea")) continue;
      const name = labelFor(el);
      if (!name) {
        add(
          "accessible-name",
          `${el.tagName.toLowerCase()}${el.getAttribute("role") ? `[role=${el.getAttribute("role")}]` : ""} has no accessible name.`,
          describe(el),
        );
      }
    }

    // Text contrast.
    const canvas = document.createElement("canvas");
    canvas.width = 1;
    canvas.height = 1;
    const ctx = canvas.getContext("2d", { willReadFrequently: true })!;
    type Rgba = [number, number, number, number];
    const parseColor = (value: string): Rgba => {
      ctx.clearRect(0, 0, 1, 1);
      ctx.fillStyle = "#000000";
      ctx.fillStyle = value;
      ctx.fillRect(0, 0, 1, 1);
      const data = ctx.getImageData(0, 0, 1, 1).data;
      return [data[0]!, data[1]!, data[2]!, data[3]! / 255];
    };
    const over = (top: Rgba, bottom: Rgba): Rgba => {
      const a = top[3];
      return [
        top[0] * a + bottom[0] * (1 - a),
        top[1] * a + bottom[1] * (1 - a),
        top[2] * a + bottom[2] * (1 - a),
        1,
      ];
    };
    const channel = (value: number) => {
      const scaled = value / 255;
      return scaled <= 0.03928 ? scaled / 12.92 : Math.pow((scaled + 0.055) / 1.055, 2.4);
    };
    const luminance = (color: Rgba) =>
      0.2126 * channel(color[0]) + 0.7152 * channel(color[1]) + 0.0722 * channel(color[2]);
    const contrast = (a: Rgba, b: Rgba) => {
      const la = luminance(a);
      const lb = luminance(b);
      const light = Math.max(la, lb);
      const dark = Math.min(la, lb);
      return (light + 0.05) / (dark + 0.05);
    };
    const rootFallback: Rgba = document.documentElement.classList.contains("dark")
      ? [12, 12, 13, 1]
      : [245, 245, 246, 1];
    const effectiveBackground = (el: Element): Rgba => {
      const layers: Rgba[] = [];
      let node: Element | null = el;
      while (node) {
        const color = parseColor(getComputedStyle(node).backgroundColor);
        if (color[3] > 0) layers.push(color);
        node = node.parentElement;
      }
      let background = rootFallback;
      for (let i = layers.length - 1; i >= 0; i -= 1) background = over(layers[i]!, background);
      return background;
    };
    const effectiveOpacity = (el: Element): number => {
      let opacity = 1;
      let node: Element | null = el;
      while (node) {
        opacity *= Number(getComputedStyle(node).opacity || "1");
        node = node.parentElement;
      }
      return opacity;
    };
    const skippedParent = (el: Element) => {
      if (el.closest(".sr-only, .visually-hidden, .hp, [hidden], [aria-hidden='true'], [inert]")) return true;
      if (el.closest("script, style, noscript, template, textarea, option, select")) return true;
      if (el.closest("svg")) return true;
      const disabled = el.closest(":disabled, [aria-disabled='true']");
      if (disabled) return true;
      return false;
    };
    const checked = new Set<Element>();
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    let node = walker.nextNode();
    while (node) {
      const text = (node.nodeValue ?? "").trim();
      const parent = node.parentElement;
      if (text && parent && !skippedParent(parent) && !checked.has(parent)) {
        const style = getComputedStyle(parent);
        if (style.display === "none" || style.visibility === "hidden") {
          node = walker.nextNode();
          continue;
        }
        const rect = parent.getBoundingClientRect();
        if (rect.width > 0 && rect.height > 0 && !isSrOnly(parent) && isVisible(parent)) {
          checked.add(parent);
          const opacity = effectiveOpacity(parent);
          if (opacity >= 1) {
            const foreground = parseColor(style.color);
            if (foreground[3] > 0) {
              const background = effectiveBackground(parent);
              const blended = over(foreground, background);
              const ratio = contrast(blended, background);
              const fontSize = Number.parseFloat(style.fontSize);
              const fontWeight = Number.parseInt(style.fontWeight, 10) || 400;
              const large = fontSize >= 24 || (fontSize >= 18.66 && fontWeight >= 700);
              const required = large ? 3 : 4.5;
              if (ratio + 0.01 < required) {
                add(
                  "color-contrast",
                  `Text contrast is ${ratio.toFixed(2)}:1 (needs ${required}:1) for "${text.slice(0, 40)}" in ${style.color} on rgb(${background[0]}, ${background[1]}, ${background[2]}).`,
                  describe(parent),
                );
              }
            }
          }
        }
      }
      node = walker.nextNode();
    }

    return violations;
  });
}

export async function expectAccessible(page: Page, label: string): Promise<void> {
  const violations = await auditA11y(page);
  if (violations.length > 0) {
    const lines = violations
      .slice(0, 40)
      .map((violation, index) => `${index + 1}. [${violation.id}] ${violation.message} -> ${violation.target}`);
    const more = violations.length > 40 ? `\n... and ${violations.length - 40} more` : "";
    throw new Error(`Accessibility violations on ${label} (${violations.length}):\n${lines.join("\n")}${more}`);
  }
}

/** Applies the app theme (localStorage + color scheme) to the current origin and reloads. */
export async function applyTheme(page: Page, theme: "light" | "dark"): Promise<void> {
  await page.emulateMedia({ colorScheme: theme });
  await page.evaluate((value) => {
    try {
      localStorage.setItem("ironpipe.theme", value);
    } catch {
      // Public pages do not have storage access in some tests; color scheme still works.
    }
  }, theme);
  await page.reload({ waitUntil: "domcontentloaded" });
}
