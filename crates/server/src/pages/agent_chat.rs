//! Server rendering for the public agent chat page and the widget script.

use std::fmt::Write as _;

use ironpipe_core::{AgentMessage, AgentRole};

use super::html::escape;
use super::layout::{Branding, render_page_with_class};

/// The script of the chat page.
pub(crate) const CHAT_JS: &str = r##"
// Builds reply markup with DOM nodes and `textContent` only, so model text is never
// parsed as HTML. The Markdown rules match the `markdown` function of the server.
(function () {
  "use strict";
  var root = document.getElementById("agent-chat");
  if (!root) { return; }
  var base = root.getAttribute("data-base");
  var form = document.getElementById("agent-form");
  var input = document.getElementById("agent-input");
  var send = document.getElementById("agent-send");
  var list = document.getElementById("agent-messages");
  var status = document.getElementById("agent-status");
  var errorBox = document.getElementById("agent-error");
  var template = document.getElementById("agent-bubble");
  var busy = false;
  var last = "";
  var failed = null;

  function el(name, text) {
    var node = document.createElement(name);
    if (text !== undefined) { node.textContent = text; }
    return node;
  }
  var word = /[\p{L}\p{N}]/u;
  var space = /\s/;
  function find(s, from, marker, limit) {
    var index = s.slice(from, from + limit + marker.length - 1).indexOf(marker);
    return index < 0 ? -1 : from + index;
  }
  function inline(parent, s, depth) {
    var plain = "";
    var at = 0;
    function flush() {
      if (plain) { parent.appendChild(document.createTextNode(plain)); plain = ""; }
    }
    while (at < s.length) {
      var found = span(s, at, depth);
      if (found) {
        flush();
        parent.appendChild(found.node);
        at = found.end;
      } else {
        plain += s[at];
        at += 1;
      }
    }
    flush();
  }
  function span(s, at, depth) {
    var ch = s[at];
    var end, node;
    if (ch === "`") {
      end = s.indexOf("`", at + 1);
      if (end <= at + 1) { return null; }
      return { node: el("code", s.slice(at + 1, end)), end: end + 1 };
    }
    if (depth >= 4) { return null; }
    if (ch === "[") {
      var close = find(s, at + 1, "](", 1000);
      if (close <= at + 1) { return null; }
      end = find(s, close + 2, ")", 2000);
      if (end < 0) { return null; }
      var url = s.slice(close + 2, end);
      if (!/^(https?:\/\/|mailto:)/i.test(url) || /[\s\u0000-\u001f\u007f]/.test(url)) { return null; }
      node = el("a");
      node.setAttribute("href", url);
      node.target = "_blank";
      node.rel = "noopener noreferrer";
      inline(node, s.slice(at + 1, close), depth + 1);
      return { node: node, end: end + 1 };
    }
    if (ch !== "*" && ch !== "_") { return null; }
    var marker = s[at + 1] === ch ? ch + ch : ch;
    var start = at + marker.length;
    function inWord(i) { return ch === "_" && i >= 0 && i < s.length && word.test(s[i]); }
    if (inWord(at - 1) || start >= s.length || space.test(s[start])) { return null; }
    end = find(s, start + 1, marker, 1000);
    if (end < 0 || space.test(s[end - 1]) || inWord(end + marker.length)) { return null; }
    node = el(marker.length === 2 ? "strong" : "em");
    inline(node, s.slice(start, end), depth + 1);
    return { node: node, end: end + marker.length };
  }
  function markdown(target, text) {
    target.textContent = "";
    var paragraph = null;
    var code = null;
    text.split(/\r?\n/).forEach(function (line) {
      if (line.trimStart().indexOf("```") === 0) {
        if (code) { code = null; return; }
        paragraph = null;
        var pre = target.appendChild(el("pre"));
        code = { node: pre.appendChild(el("code")), lines: [] };
      } else if (code) {
        code.lines.push(line);
        code.node.textContent = code.lines.join("\n");
      } else if (!line.trim()) {
        paragraph = null;
      } else {
        if (paragraph) {
          paragraph.appendChild(el("br"));
        } else {
          paragraph = target.appendChild(el("p"));
        }
        inline(paragraph, line, 0);
      }
    });
  }

  function scrollToEnd() { list.scrollTop = list.scrollHeight; }
  function userBubble(text) {
    var item = list.appendChild(el("div"));
    item.className = "bubble user";
    item.appendChild(el("div", text)).className = "bubble-content";
  }
  function assistantBubble() {
    var item = list.appendChild(template.content.firstElementChild.cloneNode(true));
    return { item: item, content: item.querySelector(".bubble-content") };
  }
  function waiting(bubble) {
    var dots = bubble.content.appendChild(el("span"));
    dots.className = "dots";
    dots.setAttribute("aria-hidden", "true");
    for (var i = 0; i < 3; i += 1) { dots.appendChild(el("i")); }
    bubble.content.appendChild(el("span", "Waiting for the reply")).className = "sr-only";
  }
  function draw(bubble, text, streaming) {
    markdown(bubble.content, text);
    if (!streaming) { return; }
    var node = bubble.content.lastElementChild || bubble.content;
    if (node.tagName === "PRE") { node = node.firstElementChild; }
    var caret = node.appendChild(el("span"));
    caret.className = "caret";
    caret.setAttribute("aria-hidden", "true");
  }
  function run(text) {
    errorBox.hidden = true;
    failed = null;
    last = text;
    busy = true;
    send.disabled = true;
    var bubble = assistantBubble();
    waiting(bubble);
    scrollToEnd();
    var reply = "";
    var finished = false;
    var scheduled = false;

    function finish() {
      finished = true;
      busy = false;
      send.disabled = false;
    }
    function paint() {
      scheduled = false;
      if (finished || !reply) { return; }
      var atEnd = list.scrollHeight - list.scrollTop - list.clientHeight < 40;
      draw(bubble, reply, true);
      if (atEnd) { scrollToEnd(); }
    }
    function fail(message) {
      if (finished) { return; }
      finish();
      if (reply) { draw(bubble, reply, false); } else { bubble.item.remove(); }
      failed = bubble.item;
      errorBox.firstElementChild.textContent = message;
      errorBox.hidden = false;
      scrollToEnd();
    }
    function handle(line) {
      if (line.indexOf("data:") !== 0 || finished) { return; }
      var event;
      try { event = JSON.parse(line.slice(5)); } catch (error) { return; }
      if (event.type === "text") {
        reply += event.text;
        if (!scheduled) { scheduled = true; window.requestAnimationFrame(paint); }
      } else if (event.type === "tool_start") {
        status.textContent = "Using a tool.";
      } else if (event.type === "done") {
        finish();
        draw(bubble, event.message.content, false);
        status.textContent = "Reply: " + bubble.content.textContent;
        scrollToEnd();
      } else if (event.type === "error") {
        fail(event.message);
      }
    }
    var interrupted = "The connection was interrupted. Check your connection and try again.";
    fetch(base + "/message", {
      method: "POST",
      credentials: "same-origin",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ message: text })
    }).then(function (response) {
      if (!response.ok || !response.body) {
        return response.json().catch(function () { return null; }).then(function (data) {
          var message = data && data.error && data.error.message;
          if (response.status === 401) { message = "Reload the page and enter the password again."; }
          fail(message || "The message could not be sent. Try again.");
        });
      }
      var reader = response.body.getReader();
      var decoder = new TextDecoder();
      var buffer = "";
      function read() {
        return reader.read().then(function (part) {
          if (part.done) { fail(interrupted); return undefined; }
          buffer += decoder.decode(part.value, { stream: true });
          var lines = buffer.split("\n");
          buffer = lines.pop();
          lines.forEach(handle);
          return read();
        });
      }
      return read();
    }).catch(function () { fail(interrupted); });
  }
  function grow() {
    input.style.height = "auto";
    input.style.height = (input.scrollHeight + 2) + "px";
  }
  form.addEventListener("submit", function (event) {
    event.preventDefault();
    var text = input.value.trim();
    input.focus();
    if (busy || !text) { return; }
    input.value = "";
    grow();
    userBubble(text);
    run(text);
  });
  input.addEventListener("input", grow);
  input.addEventListener("keydown", function (event) {
    if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
      event.preventDefault();
      form.requestSubmit();
    }
  });
  errorBox.querySelector("button").addEventListener("click", function () {
    if (busy) { return; }
    if (failed) { failed.remove(); }
    input.focus();
    run(last);
  });
  if (root.parentElement.classList.contains("embed") && window.parent !== window) {
    document.addEventListener("keydown", function (event) {
      // The message carries no data, so any parent may receive it.
      if (event.key === "Escape") { window.parent.postMessage("ironpipe-agent-close", "*"); }
    });
  }
  scrollToEnd();
})();
"##;

/// Layout of the chat page on top of the shared public styles.
const PAGE_CSS: &str = r##"
body { display: flex; flex-direction: column; height: 100vh; height: 100dvh; min-height: 0; }
.site-header { width: 100%; }
.page.agent-page {
  flex: 1; min-height: 0; max-width: 720px; display: flex; flex-direction: column;
  padding: 16px max(16px, env(safe-area-inset-right)) max(16px, env(safe-area-inset-bottom)) max(16px, env(safe-area-inset-left));
}
.page.agent-page.embed { max-width: none; padding-top: max(12px, env(safe-area-inset-top)); }
body:has(.embed) { background: transparent; }
body:has(.embed) .skip-link { display: none; }
.embed .agent-title { position: absolute; width: 1px; height: 1px; overflow: hidden; clip: rect(0, 0, 0, 0); }
#agent-chat { flex: 1; min-height: 0; display: flex; flex-direction: column; }
.agent-title { font-size: 20px; }
#agent-chat .messages { flex: 1; min-height: 0; max-height: none; }
#agent-chat .bubble { gap: 8px; align-items: flex-start; }
#agent-chat .bubble-content { max-width: min(85%, 560px); }
.bot-tile {
  flex: none; display: grid; place-items: center; width: 28px; height: 28px;
  border: 1px solid var(--border); border-radius: var(--radius-md); background: var(--card);
}
#agent-chat .bubble.assistant .bubble-content { white-space: normal; }
.bubble-content p, .bubble-content pre { margin: 0 0 8px; }
#agent-chat .bubble-content > :last-child { margin-bottom: 0; }
.bubble-content pre {
  padding: 8px 10px; overflow-x: auto; white-space: pre; overflow-wrap: normal; background: var(--card);
  border: 1px solid var(--border); border-radius: var(--radius-sm);
}
.bubble-content code { font-family: "JetBrains Mono", ui-monospace, Menlo, Consolas, monospace; font-size: 13px; }
.bubble-content a { color: inherit; }
.caret { display: inline-block; width: 2px; height: 1em; margin-left: 2px; vertical-align: text-bottom; background: currentColor; animation: pulse 1s infinite; }
.dots { display: inline-flex; gap: 4px; padding: 6px 0; }
.dots i { width: 6px; height: 6px; border-radius: 50%; background: var(--muted-foreground); animation: pulse 1.2s infinite ease-in-out; }
.dots i:nth-child(2) { animation-delay: 0.2s; }
.dots i:nth-child(3) { animation-delay: 0.4s; }
#agent-chat .alert { display: flex; gap: 12px; align-items: center; justify-content: space-between; margin-bottom: 8px; }
#agent-chat .alert[hidden] { display: none; }
#agent-chat .alert p { margin: 0; }
#agent-chat .chat-composer { flex-direction: row; align-items: flex-end; }
#agent-chat .chat-composer textarea { resize: none; overflow-y: auto; font-size: 16px; }
#agent-chat .chat-composer button { width: auto; }
@media (prefers-reduced-motion: reduce) { .dots i, .caret { animation: none !important; } }
"##;

/// The widget script, with `__CONFIG__` for the agent.
const WIDGET_TEMPLATE: &str = r##"
(function () {
  "use strict";
  var script = document.currentScript;
  if (!script) { return; }
  var config = __CONFIG__;
  if (config.allowed.indexOf(window.location.origin) === -1) {
    if (window.console) { window.console.warn("ironpipe chat is not allowed on this origin."); }
    return;
  }
  var base = new URL(script.src, window.location.href).origin;
  var dark = window.matchMedia("(prefers-color-scheme: dark)");
  var small = window.matchMedia("(max-width: 480px)");
  var frame = null;

  function style(node, values) {
    Object.keys(values).forEach(function (key) { node.style[key] = values[key]; });
  }
  function ring(node) {
    node.addEventListener("focus", function () {
      if (node.matches(":focus-visible")) {
        style(node, { outline: "2px solid " + (dark.matches ? "#f5f5f6" : "#18181b"), outlineOffset: "2px" });
      }
    });
    node.addEventListener("blur", function () { node.style.outline = ""; });
  }
  function button(label, shape) {
    var node = document.createElement("button");
    node.type = "button";
    node.setAttribute("aria-label", label);
    var ns = "http://www.w3.org/2000/svg";
    var svg = node.appendChild(document.createElementNS(ns, "svg"));
    var values = { viewBox: "0 0 24 24", width: "24", height: "24", fill: "none", stroke: "currentColor",
      "stroke-width": "2", "stroke-linecap": "round", "stroke-linejoin": "round", "aria-hidden": "true" };
    Object.keys(values).forEach(function (key) { svg.setAttribute(key, values[key]); });
    svg.appendChild(document.createElementNS(ns, "path")).setAttribute("d", shape);
    style(node, { display: "grid", placeItems: "center", padding: "0", margin: "0", cursor: "pointer" });
    ring(node);
    return node;
  }

  // Lucide `message-circle` and `x` icons.
  var launcher = button("Open chat with " + config.title, "M7.9 20A9 9 0 1 0 4 16.1L2 22Z");
  launcher.setAttribute("aria-expanded", "false");
  style(launcher, { position: "fixed", right: "max(20px, env(safe-area-inset-right))",
    bottom: "max(20px, env(safe-area-inset-bottom))", width: "56px", height: "56px", borderRadius: "50%",
    border: "0", boxShadow: "0 4px 16px rgba(0,0,0,.25)", zIndex: "2147483646" });

  var panel = document.createElement("div");
  panel.setAttribute("role", "dialog");
  panel.setAttribute("aria-label", config.title);
  style(panel, { position: "fixed", display: "none", flexDirection: "column", overflow: "hidden",
    boxSizing: "border-box", zIndex: "2147483647", boxShadow: "0 8px 32px rgba(0,0,0,.3)" });

  var bar = panel.appendChild(document.createElement("div"));
  style(bar, { display: "flex", alignItems: "center", justifyContent: "space-between", gap: "8px",
    padding: "6px 8px 6px 16px", font: "600 14px system-ui, sans-serif" });
  var heading = bar.appendChild(document.createElement("span"));
  heading.textContent = config.title;
  style(heading, { overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" });
  var close = bar.appendChild(button("Close chat", "M18 6 6 18M6 6l12 12"));
  style(close, { width: "36px", height: "36px", flex: "none", border: "0", borderRadius: "8px",
    background: "transparent", color: "inherit" });

  function theme() {
    var isDark = dark.matches;
    style(launcher, { background: config.background || (isDark ? "#f5f5f6" : "#18181b"),
      color: config.foreground || (isDark ? "#151517" : "#ffffff") });
    style(panel, { background: isDark ? "#0c0c0d" : "#f5f5f6", color: isDark ? "#f5f5f6" : "#18181b",
      border: "1px solid " + (isDark ? "#323237" : "#dcdce0") });
  }
  function layout() {
    if (small.matches) {
      style(panel, { left: "0", top: "0", right: "0", bottom: "0", width: "100%", height: "100%",
        borderRadius: "0", paddingTop: "env(safe-area-inset-top)" });
    } else {
      style(panel, { left: "", top: "", right: "20px", bottom: "88px", width: "380px",
        height: "min(600px, calc(100vh - 108px))", borderRadius: "10px", paddingTop: "0" });
    }
  }
  function setOpen(open) {
    if (open && !frame) {
      frame = panel.appendChild(document.createElement("iframe"));
      frame.title = config.title;
      frame.setAttribute("allow", "clipboard-write");
      frame.src = base + "/agent/" + encodeURIComponent(config.slug) + "?embed=1";
      style(frame, { flex: "1", width: "100%", minHeight: "0", border: "0" });
    }
    panel.style.display = open ? "flex" : "none";
    launcher.setAttribute("aria-expanded", open ? "true" : "false");
    (open ? close : launcher).focus();
  }

  launcher.addEventListener("click", function () { setOpen(panel.style.display === "none"); });
  close.addEventListener("click", function () { setOpen(false); });
  panel.addEventListener("keydown", function (event) {
    if (event.key === "Escape") { setOpen(false); }
  });
  // Escape pressed inside the frame arrives as a message.
  window.addEventListener("message", function (event) {
    if (frame && event.source === frame.contentWindow && event.origin === base &&
        event.data === "ironpipe-agent-close") {
      setOpen(false);
    }
  });
  dark.addEventListener("change", theme);
  small.addEventListener("change", layout);
  theme();
  layout();
  function mount() {
    document.body.appendChild(panel);
    document.body.appendChild(launcher);
  }
  if (document.body) { mount(); } else { document.addEventListener("DOMContentLoaded", mount); }
})();
"##;

/// How far a closing Markdown marker may be from its opening one.
const MAX_SPAN_CHARS: usize = 1_000;
/// Longest link target.
const MAX_URL_CHARS: usize = 2_000;
/// Deepest nesting of emphasis and links.
const MAX_DEPTH: u8 = 4;

/// Lucide `bot` icon.
const BOT_ICON: &str = "<span class=\"bot-tile\" aria-hidden=\"true\"><svg viewBox=\"0 0 24 24\" width=\"16\" height=\"16\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M12 8V4H8\"/><rect width=\"16\" height=\"12\" x=\"4\" y=\"8\" rx=\"2\"/><path d=\"M2 14h2M20 14h2M15 13v2M9 13v2\"/></svg></span>";

/// Renders the Markdown subset shown in replies. All text is escaped; only
/// `http`, `https`, and `mailto` links become anchors. `chat.js` follows the
/// same rules for streamed text.
pub(crate) fn markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut paragraph = false;
    let mut code = false;
    let mut first_code_line = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            if code {
                out.push_str("</code></pre>");
            } else {
                if paragraph {
                    out.push_str("</p>");
                    paragraph = false;
                }
                out.push_str("<pre><code>");
                first_code_line = true;
            }
            code = !code;
        } else if code {
            if !first_code_line {
                out.push('\n');
            }
            first_code_line = false;
            out.push_str(&escape(line));
        } else if line.trim().is_empty() {
            if paragraph {
                out.push_str("</p>");
                paragraph = false;
            }
        } else {
            out.push_str(if paragraph { "<br>" } else { "<p>" });
            paragraph = true;
            let chars: Vec<char> = line.chars().collect();
            inline(&chars, 0, &mut out);
        }
    }
    if code {
        out.push_str("</code></pre>");
    }
    if paragraph {
        out.push_str("</p>");
    }
    out
}

fn push_text(chars: &[char], out: &mut String) {
    let mut buffer = [0; 4];
    for ch in chars {
        out.push_str(&escape(ch.encode_utf8(&mut buffer)));
    }
}

/// The index where `marker` next starts, searching at most `limit` characters.
fn find(chars: &[char], from: usize, marker: &[char], limit: usize) -> Option<usize> {
    let end = chars.len().min(from.saturating_add(limit));
    (from..end).find(|&at| chars[at..].starts_with(marker))
}

fn inline(chars: &[char], depth: u8, out: &mut String) {
    let mut at = 0;
    while at < chars.len() {
        if let Some(next) = span(chars, at, depth, out) {
            at = next;
        } else {
            push_text(&chars[at..=at], out);
            at += 1;
        }
    }
}

/// Renders the span starting at `at` and returns where it ends.
fn span(chars: &[char], at: usize, depth: u8, out: &mut String) -> Option<usize> {
    let ch = chars[at];
    if ch == '`' {
        let end = find(chars, at + 1, &['`'], usize::MAX)?;
        if end == at + 1 {
            return None;
        }
        out.push_str("<code>");
        push_text(&chars[at + 1..end], out);
        out.push_str("</code>");
        return Some(end + 1);
    }
    if depth >= MAX_DEPTH {
        return None;
    }
    if ch == '[' {
        let close = find(chars, at + 1, &[']', '('], MAX_SPAN_CHARS)?;
        let end = find(chars, close + 2, &[')'], MAX_URL_CHARS)?;
        let url: String = chars[close + 2..end].iter().collect();
        if close == at + 1 || !safe_link(&url) {
            return None;
        }
        let _ = write!(
            out,
            "<a href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">",
            escape(&url)
        );
        inline(&chars[at + 1..close], depth + 1, out);
        out.push_str("</a>");
        return Some(end + 1);
    }
    if ch != '*' && ch != '_' {
        return None;
    }
    let size = if chars.get(at + 1) == Some(&ch) { 2 } else { 1 };
    let marker = &[ch, ch][..size];
    let start = at + size;
    // Underscores inside words, as in `snake_case`, are not emphasis.
    let in_word = |index: Option<usize>| {
        ch == '_'
            && index
                .and_then(|i| chars.get(i))
                .is_some_and(|c| c.is_alphanumeric())
    };
    if in_word(at.checked_sub(1)) || chars.get(start).is_none_or(|c| c.is_whitespace()) {
        return None;
    }
    let end = find(chars, start + 1, marker, MAX_SPAN_CHARS)?;
    if chars[end - 1].is_whitespace() || in_word(Some(end + size)) {
        return None;
    }
    let tag = if size == 2 { "strong" } else { "em" };
    let _ = write!(out, "<{tag}>");
    inline(&chars[start..end], depth + 1, out);
    let _ = write!(out, "</{tag}>");
    Some(end + size)
}

fn safe_link(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    ["http://", "https://", "mailto:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// What the chat page shows.
pub(crate) struct ChatPage<'a> {
    /// Agent title.
    pub(crate) heading: &'a str,
    /// Path of the page, `/agent/{slug}`.
    pub(crate) base: &'a str,
    /// First message of a new conversation.
    pub(crate) welcome: &'a str,
    /// Stored messages of the visitor.
    pub(crate) history: &'a [AgentMessage],
    /// Whether the page fills the widget frame.
    pub(crate) embed: bool,
}

/// Renders the whole chat page.
pub(crate) fn render(branding: &Branding, page: &ChatPage<'_>) -> String {
    let mut body = String::new();
    let _ = write!(body, "<style>{PAGE_CSS}</style>");
    let _ = write!(
        body,
        "<section id=\"agent-chat\" data-base=\"{}\">\n<h1 class=\"agent-title\">{}</h1>\n\
         <div id=\"agent-messages\" class=\"messages\" role=\"log\" aria-live=\"off\" aria-label=\"Conversation\" tabindex=\"0\">\n",
        escape(page.base),
        escape(page.heading),
    );
    if !page.welcome.trim().is_empty() {
        assistant_bubble(&mut body, page.welcome);
    }
    for message in page.history {
        match message.role {
            AgentRole::User => {
                let _ = writeln!(
                    body,
                    "<div class=\"bubble user\"><div class=\"bubble-content\">{}</div></div>",
                    escape(&message.content)
                );
            }
            // Text written before a tool call is part of the call, not a reply.
            AgentRole::Assistant if message.tool_calls.is_empty() => {
                assistant_bubble(&mut body, &message.content);
            }
            AgentRole::Assistant | AgentRole::Tool => {}
        }
    }
    let _ = write!(
        body,
        "</div>\n<p id=\"agent-status\" class=\"sr-only\" role=\"status\" aria-live=\"polite\"></p>\n\
         <template id=\"agent-bubble\"><div class=\"bubble assistant\">{BOT_ICON}<div class=\"bubble-content\"></div></div></template>\n\
         <div id=\"agent-error\" class=\"alert\" role=\"alert\" hidden><p></p><button type=\"button\" class=\"secondary\">Retry</button></div>\n\
         <noscript><p class=\"alert\">Turn on JavaScript to chat.</p></noscript>\n\
         <form id=\"agent-form\" class=\"chat-composer\">\n\
         <label class=\"sr-only\" for=\"agent-input\">Message</label>\
         <textarea id=\"agent-input\" rows=\"1\" maxlength=\"4000\" placeholder=\"Type a message\"></textarea>\
         <button type=\"submit\" id=\"agent-send\">Send</button>\n</form>\n</section>"
    );
    let script = format!("{}/chat.js", page.base);
    // Embedded pages keep the owner's color but not the header.
    let branding = if page.embed {
        Branding {
            primary: branding.primary.clone(),
            ..Branding::default()
        }
    } else {
        branding.clone()
    };
    let class = if page.embed {
        "page agent-page embed"
    } else {
        "page agent-page"
    };
    render_page_with_class(&branding, page.heading, &body, &[&script], class)
        // Without `viewport-fit=cover`, phones report no safe areas.
        .replacen(
            "initial-scale=1\"",
            "initial-scale=1, viewport-fit=cover\"",
            1,
        )
}

fn assistant_bubble(out: &mut String, text: &str) {
    let _ = writeln!(
        out,
        "<div class=\"bubble assistant\">{BOT_ICON}<div class=\"bubble-content\">{}</div></div>",
        markdown(text)
    );
}

/// The widget script of one agent, which only runs on the allowed origins.
pub(crate) fn widget_javascript(
    slug: &str,
    title: &str,
    allowed_origins: &[String],
    branding: &Branding,
) -> String {
    let color = branding.primary.as_ref();
    let config = serde_json::json!({
        "slug": slug,
        "title": title,
        "allowed": allowed_origins,
        "background": color.map(|color| &color.primary),
        "foreground": color.map(|color| &color.foreground),
    })
    .to_string()
    .replace('<', "\\u003c");
    WIDGET_TEMPLATE.replace("__CONFIG__", &config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_the_markdown_subset() {
        assert_eq!(
            markdown(
                "**bold** and *it* with `a<b`\nnext snake_case_name\n\n```rust\n<x>\n\ny\n```"
            ),
            "<p><strong>bold</strong> and <em>it</em> with <code>a&lt;b</code><br>next snake_case_name</p>\
             <pre><code>&lt;x&gt;\n\ny</code></pre>"
        );
        assert_eq!(
            markdown("[_docs_](https://example.com/a?b=1&c=\"2\")"),
            "<p><a href=\"https://example.com/a?b=1&amp;c=&quot;2&quot;\" target=\"_blank\" \
             rel=\"noopener noreferrer\"><em>docs</em></a></p>"
        );
        assert_eq!(markdown("2 * 3 * 4"), "<p>2 * 3 * 4</p>");
        assert_eq!(markdown("```\nopen"), "<pre><code>open</code></pre>");
    }

    #[test]
    fn never_emits_markup_or_unsafe_links() {
        for text in [
            "<script>alert(1)</script>",
            "[x](javascript:alert(1))",
            "[x](data:text/html,hi)",
            "[x](https://a b)",
            "**<img src=x onerror=alert(1)>**",
        ] {
            let html = markdown(text);
            assert!(!html.contains("<script"), "{html}");
            assert!(!html.contains("<img"), "{html}");
            assert!(!html.contains("<a "), "{html}");
        }
    }

    #[test]
    fn long_runs_of_markers_stay_bounded() {
        for marker in ["*", "_", "[", "`", "[a](", "**a "] {
            let text = marker.repeat(20_000);
            assert!(markdown(&text).len() < text.len() * 10);
        }
    }
}
