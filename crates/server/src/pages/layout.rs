//! Shared shell for the server-rendered public pages.
//!
//! Public forms, chats, resume links, and error pages all use [`render_page`] so
//! they share the design tokens, accessibility defaults, and responsive layout.

use axum::{
    body::Body,
    http::{
        HeaderValue, StatusCode,
        header::{
            CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, REFERRER_POLICY, X_FRAME_OPTIONS,
        },
    },
    response::Response,
};
use ironpipe_core::store::StoreError;

use crate::state::AppState;

use super::html::escape;

/// Setting key for the owner's public page title.
pub(crate) const PUBLIC_TITLE_SETTING: &str = "public_title";
/// Setting key for the owner's public page logo URL.
pub(crate) const PUBLIC_LOGO_SETTING: &str = "public_logo";
/// Setting key for the owner's public page primary color, as `#rrggbb` or `#rgb`.
pub(crate) const PUBLIC_PRIMARY_COLOR_SETTING: &str = "public_primary_color";

/// Longest owner title shown on public pages.
const MAX_TITLE_CHARS: usize = 120;
/// Longest logo URL accepted.
const MAX_LOGO_CHARS: usize = 2000;

/// An owner-chosen primary color with an accessible foreground and hover color.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AccessibleColor {
    /// Normalized `#rrggbb` primary color.
    pub(crate) primary: String,
    /// Normalized `#rrggbb` hover color.
    pub(crate) hover: String,
    /// `#ffffff` or `#000000`, whichever contrasts more with the primary color.
    pub(crate) foreground: String,
}

/// Owner branding read from workspace settings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Branding {
    /// Site title, if set.
    pub(crate) title: Option<String>,
    /// Logo URL, if set and safe to render.
    pub(crate) logo: Option<String>,
    /// Primary color, if set and valid.
    pub(crate) primary: Option<AccessibleColor>,
}

impl Branding {
    /// Reads the owner's branding settings, ignoring invalid values.
    ///
    /// # Errors
    ///
    /// Returns a storage error when the settings cannot be read.
    pub(crate) async fn load(state: &AppState) -> Result<Self, StoreError> {
        let store = state.store();
        let title = store
            .get_setting(PUBLIC_TITLE_SETTING)
            .await?
            .and_then(|value| value.as_str().map(str::to_owned))
            .map(|title| {
                title
                    .trim()
                    .chars()
                    .take(MAX_TITLE_CHARS)
                    .collect::<String>()
            })
            .filter(|title| !title.is_empty());
        let logo = store
            .get_setting(PUBLIC_LOGO_SETTING)
            .await?
            .and_then(|value| value.as_str().map(str::to_owned))
            .and_then(|logo| safe_logo_url(logo.trim()));
        let primary = store
            .get_setting(PUBLIC_PRIMARY_COLOR_SETTING)
            .await?
            .and_then(|value| value.as_str().map(str::to_owned))
            .and_then(|color| AccessibleColor::parse(&color));
        Ok(Self {
            title,
            logo,
            primary,
        })
    }

    /// Loads branding for an error page, falling back to defaults on a storage error.
    pub(crate) async fn load_or_default(state: &AppState) -> Self {
        Self::load(state).await.unwrap_or_else(|error| {
            tracing::warn!(%error, "could not read public page branding");
            Self::default()
        })
    }
}

impl AccessibleColor {
    /// Parses `#rgb` or `#rrggbb` and picks a readable foreground.
    #[must_use]
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let (r, g, b) = parse_hex(text.trim())?;
        let primary = format!("#{r:02x}{g:02x}{b:02x}");
        let with_white = contrast_ratio(luminance(r, g, b), 1.0);
        let with_black = contrast_ratio(luminance(r, g, b), 0.0);
        let (foreground, fg_rgb, opposite_rgb) = if with_white >= with_black {
            ("#ffffff".to_owned(), [255u8; 3], [0u8; 3])
        } else {
            ("#000000".to_owned(), [0u8; 3], [255u8; 3])
        };
        let fg_luminance = luminance(fg_rgb[0], fg_rgb[1], fg_rgb[2]);
        // Hover moves slightly toward the text color, or away from it if that would
        // drop the hover contrast below 4.5:1.
        let mut hover_rgb = mix([r, g, b], fg_rgb, 0.10);
        let hover_luminance = luminance(hover_rgb[0], hover_rgb[1], hover_rgb[2]);
        if contrast_ratio(hover_luminance, fg_luminance) < 4.5 {
            hover_rgb = mix([r, g, b], opposite_rgb, 0.10);
        }
        let hover = format!(
            "#{:02x}{:02x}{:02x}",
            hover_rgb[0], hover_rgb[1], hover_rgb[2]
        );
        Some(Self {
            primary,
            hover,
            foreground,
        })
    }
}

/// Validates a logo URL: an absolute `http(s)` URL or a same-origin path.
fn safe_logo_url(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.chars().count() > MAX_LOGO_CHARS {
        return None;
    }
    if raw.chars().any(|ch| ch.is_control() || ch.is_whitespace()) {
        return None;
    }
    let allowed = raw.starts_with("https://")
        || raw.starts_with("http://")
        || (raw.starts_with('/') && !raw.starts_with("//"));
    if allowed { Some(raw.to_owned()) } else { None }
}

fn parse_hex(text: &str) -> Option<(u8, u8, u8)> {
    let digits = text.strip_prefix('#')?;
    match digits.len() {
        3 => {
            let mut channels = [0u8; 3];
            for (i, ch) in digits.chars().enumerate() {
                let value = ch.to_digit(16)? as u8;
                channels[i] = value * 16 + value;
            }
            Some((channels[0], channels[1], channels[2]))
        }
        6 => {
            let r = u8::from_str_radix(&digits[0..2], 16).ok()?;
            let g = u8::from_str_radix(&digits[2..4], 16).ok()?;
            let b = u8::from_str_radix(&digits[4..6], 16).ok()?;
            Some((r, g, b))
        }
        _ => None,
    }
}

fn channel_luminance(value: u8) -> f64 {
    let scaled = f64::from(value) / 255.0;
    if scaled <= 0.039_28 {
        scaled / 12.92
    } else {
        ((scaled + 0.055) / 1.055).powf(2.4)
    }
}

fn luminance(r: u8, g: u8, b: u8) -> f64 {
    0.2126 * channel_luminance(r) + 0.7152 * channel_luminance(g) + 0.0722 * channel_luminance(b)
}

fn contrast_ratio(first: f64, second: f64) -> f64 {
    let lighter = first.max(second);
    let darker = first.min(second);
    (lighter + 0.05) / (darker + 0.05)
}

fn mix(base: [u8; 3], other: [u8; 3], amount: f64) -> [u8; 3] {
    let mix_channel = |a: u8, b: u8| -> u8 {
        let value = f64::from(a) * (1.0 - amount) + f64::from(b) * amount;
        value.round().clamp(0.0, 255.0) as u8
    };
    [
        mix_channel(base[0], other[0]),
        mix_channel(base[1], other[1]),
        mix_channel(base[2], other[2]),
    ]
}

/// Renders a full public page around `body_html`.
///
/// `body_html` must already be escaped by the caller. `scripts` are same-origin
/// script paths.
#[must_use]
pub(crate) fn render_page(
    branding: &Branding,
    title: &str,
    body_html: &str,
    scripts: &[&str],
) -> String {
    render_page_with_class(branding, title, body_html, scripts, "page")
}

/// Renders a full public page with an explicit `<main>` class list.
#[must_use]
pub(crate) fn render_page_with_class(
    branding: &Branding,
    title: &str,
    body_html: &str,
    scripts: &[&str],
    main_class: &str,
) -> String {
    let mut out = String::with_capacity(body_html.len() + 8_000);
    out.push_str("<!doctype html>\n<html lang=\"en\">\n<head>\n");
    out.push_str("<meta charset=\"utf-8\">\n");
    out.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    out.push_str("<meta name=\"color-scheme\" content=\"light dark\">\n");
    out.push_str("<title>");
    out.push_str(&escape(title));
    out.push_str("</title>\n<style>");
    out.push_str(BASE_CSS);
    if let Some(color) = &branding.primary {
        out.push_str(":root{--primary:");
        out.push_str(&color.primary);
        out.push_str(";--primary-hover:");
        out.push_str(&color.hover);
        out.push_str(";--primary-foreground:");
        out.push_str(&color.foreground);
        out.push_str(";}\n");
    }
    out.push_str("</style>\n</head>\n<body>\n");
    out.push_str("<a class=\"skip-link\" href=\"#main\">Skip to content</a>\n");
    if branding.logo.is_some() || branding.title.is_some() {
        out.push_str("<header class=\"site-header\"><div class=\"site-brand\">\n");
        if let Some(logo) = &branding.logo {
            out.push_str("<img class=\"logo\" src=\"");
            out.push_str(&escape(logo));
            out.push_str("\" alt=\"\">");
        }
        if let Some(site_title) = &branding.title {
            out.push_str("<span class=\"site-title\">");
            out.push_str(&escape(site_title));
            out.push_str("</span>");
        }
        out.push_str("\n</div></header>\n");
    }
    out.push_str("<main id=\"main\" class=\"");
    out.push_str(&escape(main_class));
    out.push_str("\">\n");
    out.push_str(body_html);
    out.push_str("\n</main>\n");
    for script in scripts {
        out.push_str("<script src=\"");
        out.push_str(&escape(script));
        out.push_str("\" defer></script>\n");
    }
    out.push_str("</body>\n</html>\n");
    out
}

/// Content security policy for a page without scripts.
#[must_use]
pub(crate) fn csp_plain(frame_ancestors: &str) -> String {
    format!(
        "default-src 'none'; style-src 'unsafe-inline'; img-src 'self' data: https: http:; \
         form-action 'self'; base-uri 'none'; frame-ancestors {frame_ancestors}; object-src 'none'"
    )
}

/// Content security policy for the chat page, which loads same-origin scripts.
#[must_use]
pub(crate) fn csp_scripted(frame_ancestors: &str) -> String {
    format!(
        "default-src 'none'; script-src 'self'; style-src 'unsafe-inline'; img-src 'self' data: https: http:; \
         connect-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors {frame_ancestors}; object-src 'none'"
    )
}

/// Builds an HTML response with a strict content security policy and no caching.
pub(crate) fn html_response(
    status: StatusCode,
    body: String,
    csp: &str,
    allow_framing: bool,
) -> Response {
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str("text/html; charset=utf-8") {
        headers.insert(CONTENT_TYPE, value);
    }
    if let Ok(value) = HeaderValue::from_str("no-store") {
        headers.insert(CACHE_CONTROL, value);
    }
    if let Ok(value) = HeaderValue::from_str(csp) {
        headers.insert(CONTENT_SECURITY_POLICY, value);
    }
    // Public pages post their own forms; `no-referrer` makes Chromium send
    // `Origin: null` on those posts, so keep referrers same-origin only.
    headers.insert(REFERRER_POLICY, HeaderValue::from_static("same-origin"));
    if allow_framing {
        // Browsers use the CSP frame-ancestors list. An empty header keeps the
        // security middleware from adding its DENY default, which older browsers
        // would honor instead.
        headers.insert(X_FRAME_OPTIONS, HeaderValue::from_static(""));
    }
    response
}

/// A plain text or JavaScript asset response.
pub(crate) fn asset_response(
    status: StatusCode,
    content_type: &'static str,
    body: String,
    cache_control: &'static str,
) -> Response {
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static(cache_control));
    response
}

const BASE_CSS: &str = r##"
:root {
  color-scheme: light dark;
  --background: light-dark(#f5f5f6, #0c0c0d);
  --panel: light-dark(#ffffff, #151517);
  --card: light-dark(#ffffff, #1e1e21);
  --hover: light-dark(#ececee, #2a2a2e);
  --foreground: light-dark(#18181b, #f5f5f6);
  --muted-foreground: light-dark(#66666e, #a0a0a8);
  --border: light-dark(#dcdce0, #323237);
  --input: light-dark(#85858e, #74747d);
  --ring: light-dark(#18181b, #f5f5f6);
  --primary: light-dark(#18181b, #f5f5f6);
  --primary-hover: light-dark(#3a3a40, #d4d4d8);
  --primary-foreground: light-dark(#ffffff, #151517);
  --status-failed: light-dark(#b92b2b, #ff9a90);
  --status-success: light-dark(#1b7040, #7ccf98);
  --duration-fast: 120ms;
  --duration-base: 200ms;
  --ease: cubic-bezier(0.2, 0, 0, 1);
  --radius-sm: 6px;
  --radius-md: 8px;
  --radius-lg: 10px;
  --font-sans: Inter, system-ui, -apple-system, "Segoe UI", sans-serif;
}
* { box-sizing: border-box; }
html { -webkit-text-size-adjust: 100%; }
body {
  margin: 0;
  min-height: 100vh;
  background: var(--background);
  color: var(--foreground);
  font-family: var(--font-sans);
  font-size: 14px;
  line-height: 1.45;
}
.sr-only {
  position: absolute;
  width: 1px;
  height: 1px;
  padding: 0;
  margin: -1px;
  overflow: hidden;
  clip: rect(0, 0, 0, 0);
  white-space: nowrap;
  border: 0;
}
.skip-link {
  position: absolute;
  left: 8px;
  top: -48px;
  z-index: 10;
  padding: 8px 12px;
  border-radius: var(--radius-md);
  background: var(--primary);
  color: var(--primary-foreground);
  font-weight: 500;
  text-decoration: none;
  transition: top var(--duration-fast) var(--ease);
}
.skip-link:focus { top: 8px; }
:focus-visible { outline: 2px solid var(--ring); outline-offset: 2px; }
.site-header {
  max-width: 720px;
  margin: 0 auto;
  padding: 16px 16px 0;
}
.site-brand { display: flex; align-items: center; gap: 10px; min-width: 0; }
.logo { display: block; max-height: 32px; max-width: 140px; width: auto; height: auto; object-fit: contain; }
.site-title { font-size: 14px; font-weight: 600; overflow-wrap: anywhere; }
.page {
  width: 100%;
  max-width: 560px;
  margin: 0 auto;
  padding: 24px 16px 40px;
}
.page.chat-page { max-width: 720px; }
.card {
  background: var(--card);
  border: 1px solid var(--border);
  border-radius: var(--radius-lg);
  padding: 20px;
}
h1 { margin: 0 0 8px; font-size: 26px; line-height: 1.25; font-weight: 600; overflow-wrap: anywhere; }
h2 { margin: 0 0 8px; font-size: 20px; line-height: 1.25; font-weight: 600; }
p { margin: 0 0 16px; }
.description { color: var(--muted-foreground); white-space: pre-wrap; overflow-wrap: anywhere; }
.field { margin: 0 0 16px; }
.field label { display: block; margin-bottom: 4px; font-size: 13px; font-weight: 500; overflow-wrap: anywhere; }
.field input[type="text"],
.field input[type="email"],
.field input[type="number"],
.field input[type="date"],
.field input[type="password"],
.field select,
.field textarea {
  width: 100%;
  min-width: 0;
  min-height: 38px;
  padding: 8px 10px;
  border: 1px solid var(--input);
  border-radius: var(--radius-md);
  background: var(--card);
  color: var(--foreground);
  font: inherit;
}
.field textarea { min-height: 96px; resize: vertical; }
.field input::placeholder, .field textarea::placeholder { color: var(--muted-foreground); opacity: 1; }
.field [aria-invalid="true"] { border-color: var(--status-failed); }
.check-label { display: flex; align-items: flex-start; gap: 8px; font-weight: 400; }
.check-label input[type="checkbox"] { width: 18px; height: 18px; margin: 2px 0 0; accent-color: var(--primary); flex: none; }
.field-error { margin: 4px 0 0; font-size: 12px; color: var(--status-failed); overflow-wrap: anywhere; }
.alert {
  margin: 0 0 16px;
  padding: 12px;
  border: 1px solid var(--status-failed);
  border-radius: var(--radius-md);
  color: var(--status-failed);
  overflow-wrap: anywhere;
}
.alert p { margin: 0 0 8px; }
.alert p:last-child { margin-bottom: 0; }
.alert ul { margin: 0; padding-left: 20px; }
.alert a { color: inherit; }
.hp { position: absolute; left: -10000px; width: 1px; height: 1px; overflow: hidden; }
button, .button-link {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-height: 38px;
  padding: 8px 14px;
  border: 1px solid transparent;
  border-radius: var(--radius-md);
  background: var(--primary);
  color: var(--primary-foreground);
  font: inherit;
  font-weight: 500;
  cursor: pointer;
  text-decoration: none;
  transition: background var(--duration-fast) var(--ease);
}
button:hover, .button-link:hover { background: var(--primary-hover); }
button:disabled { opacity: 0.5; cursor: not-allowed; }
button.secondary {
  background: var(--card);
  color: var(--foreground);
  border-color: var(--border);
}
button.secondary:hover { background: var(--hover); }
button.ghost {
  background: transparent;
  color: var(--foreground);
  border-color: transparent;
  padding: 8px 10px;
}
button.ghost:hover { background: var(--hover); }
.actions { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; }
.output {
  margin: 0;
  padding: 12px;
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
  background: var(--background);
  color: var(--foreground);
  font-family: "JetBrains Mono", ui-monospace, Menlo, Consolas, monospace;
  font-size: 13px;
  line-height: 1.55;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
.confirmation { white-space: pre-wrap; overflow-wrap: anywhere; }
.chat-header { display: flex; flex-wrap: wrap; align-items: flex-start; justify-content: space-between; gap: 8px; margin-bottom: 12px; }
.messages {
  display: flex;
  flex-direction: column;
  gap: 10px;
  min-height: 120px;
  max-height: 60vh;
  overflow-y: auto;
  padding: 4px 2px 8px;
  margin-bottom: 12px;
}
.bubble { display: flex; }
.bubble.user { justify-content: flex-end; }
.bubble.assistant { justify-content: flex-start; }
.bubble-content {
  max-width: min(85%, 560px);
  padding: 10px 12px;
  border-radius: var(--radius-lg);
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  line-height: 1.45;
}
.bubble.user .bubble-content { background: var(--primary); color: var(--primary-foreground); }
.bubble.assistant .bubble-content { background: var(--hover); color: var(--foreground); }
.bubble-content p { margin: 0 0 8px; }
.bubble-content p:last-of-type { margin-bottom: 8px; }
.bubble-error { color: var(--status-failed); }
.typing-dots { display: inline-block; letter-spacing: 2px; animation: pulse 1.2s infinite ease-in-out; }
@keyframes pulse { 0%, 100% { opacity: 0.35; } 50% { opacity: 1; } }
.chat-form { display: flex; flex-direction: column; gap: 8px; }
.chat-form label { display: block; font-size: 13px; font-weight: 500; }
.chat-composer { display: flex; gap: 8px; align-items: flex-end; }
.chat-composer textarea {
  flex: 1 1 auto;
  min-width: 0;
  min-height: 40px;
  max-height: 160px;
  padding: 8px 10px;
  border: 1px solid var(--input);
  border-radius: var(--radius-md);
  background: var(--card);
  color: var(--foreground);
  font: inherit;
  resize: vertical;
}
.chat-composer button { flex: none; }
@media (max-width: 480px) {
  .page { padding: 16px 12px 32px; }
  .card { padding: 16px; }
  .site-header { padding: 12px 12px 0; }
  h1 { font-size: 22px; }
  .chat-composer { flex-direction: column; align-items: stretch; }
  .chat-composer button { width: 100%; }
  .bubble-content { max-width: 92%; }
  .messages { max-height: 55vh; }
}
@media (prefers-reduced-motion: reduce) {
  *, *::before, *::after {
    animation-duration: 0ms !important;
    animation-iteration-count: 1 !important;
    transition-duration: 0ms !important;
  }
}
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_a_readable_foreground_for_every_primary_color() {
        for color in [
            "#000000", "#ffffff", "#ffff00", "#1d5fc4", "#7d5700", "#777777", "#767676", "#b92b2b",
            "#f5f5f6", "#18181b", "#abc",
        ] {
            let parsed = AccessibleColor::parse(color).expect("valid color");
            let (r, g, b) = parse_hex(&parsed.primary).unwrap();
            let fg = if parsed.foreground == "#ffffff" {
                1.0
            } else {
                0.0
            };
            let ratio = contrast_ratio(luminance(r, g, b), fg);
            assert!(
                ratio >= 4.5,
                "{color} gave foreground {} with contrast {ratio}",
                parsed.foreground
            );
            let hover = AccessibleColor::parse(&parsed.hover).unwrap();
            let (hr, hg, hb) = parse_hex(&hover.primary).unwrap();
            let hover_ratio = contrast_ratio(luminance(hr, hg, hb), fg);
            assert!(hover_ratio >= 4.5, "{color} hover contrast {hover_ratio}");
            assert_ne!(parsed.primary, parsed.hover, "{color} hover should differ");
        }
        assert_eq!(
            AccessibleColor::parse("#ffff00").unwrap().foreground,
            "#000000"
        );
        assert_eq!(
            AccessibleColor::parse("#000000").unwrap().foreground,
            "#ffffff"
        );
        assert!(AccessibleColor::parse("red").is_none());
        assert!(AccessibleColor::parse("#12345").is_none());
    }

    #[test]
    fn logo_urls_are_restricted_to_safe_schemes() {
        assert!(safe_logo_url("https://example.com/logo.png").is_some());
        assert!(safe_logo_url("/assets/logo.png").is_some());
        assert!(safe_logo_url("javascript:alert(1)").is_none());
        assert!(safe_logo_url("//evil.example/logo.png").is_none());
        assert!(safe_logo_url("data:image/svg+xml,x").is_none());
        assert!(safe_logo_url("https://example.com/a b.png").is_none());
    }

    #[test]
    fn page_escapes_title_and_branding() {
        let branding = Branding {
            title: Some("<b>Brand</b>".to_owned()),
            logo: Some("/logo\" onerror=\"alert(1)".to_owned()),
            primary: AccessibleColor::parse("#ff0000"),
        };
        let html = render_page(&branding, "<script>alert(1)</script>", "<p>ok</p>", &[]);
        assert!(!html.contains("<script>alert(1)</script>"));
        assert!(!html.contains("<b>Brand</b>"));
        assert!(!html.contains("onerror=\"alert"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    }
}
