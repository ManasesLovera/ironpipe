//! Turns a cURL command into `action.http` parameters without running a shell.

use std::fmt;

use serde_json::{Map, Value, json};

use super::METHODS;

const DEFAULT_REDIRECTS: u64 = 5;
const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const DEFAULT_CONCURRENCY: u64 = 4;
const DEFAULT_MAX_RESPONSE_BYTES: u64 = 5 * 1024 * 1024;

/// Why a cURL command could not be turned into parameters. The message never contains
/// credential values from the command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurlImportError {
    /// What is wrong and how to fix the command.
    pub message: String,
}

impl CurlImportError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for CurlImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CurlImportError {}

#[derive(Default)]
struct Parsed {
    url: Option<String>,
    method: Option<String>,
    headers: Vec<(String, String)>,
    data: Vec<String>,
    urlencoded: Vec<(String, String)>,
    json_value: Option<String>,
    follow: bool,
    max_redirects: Option<u64>,
    timeout_ms: Option<u64>,
    include: bool,
    head: bool,
    get: bool,
}

/// Parses a cURL command into parameters for the HTTP Request step.
///
/// The command is tokenized as a shell would, but nothing is executed. Credentials
/// (`-u`, cookies, `Authorization` headers, and `--oauth2-bearer`) are refused so they
/// never end up in workflow parameters: choose a credential in the step instead.
///
/// # Errors
///
/// Returns an error when the command is malformed or uses an option that cannot be
/// represented, with a message that never includes secret values.
pub fn import_curl(command: &str) -> Result<Value, CurlImportError> {
    let command = strip_line_continuations(command);
    let tokens = shlex::split(&command).ok_or_else(|| {
        CurlImportError::new("The command has an unmatched quote or a trailing escape.")
    })?;
    let Some((program, arguments)) = tokens.split_first() else {
        return Err(CurlImportError::new(
            "Paste a cURL command that starts with curl.",
        ));
    };
    if !is_curl(program) {
        return Err(CurlImportError::new(
            "The command must start with curl. Paste the whole cURL command.",
        ));
    }

    let mut parsed = Parsed::default();
    let mut index = 0;
    let mut options_done = false;
    while index < arguments.len() {
        let token = &arguments[index];
        index += 1;
        if options_done || !token.starts_with('-') || token == "-" {
            set_url(&mut parsed, token)?;
            continue;
        }
        if token == "--" {
            options_done = true;
            continue;
        }
        if let Some(long) = token.strip_prefix("--") {
            let (name, inline) = match long.split_once('=') {
                Some((name, value)) => (name, Some(value.to_owned())),
                None => (long, None),
            };
            let mut value = || -> Result<String, CurlImportError> {
                if let Some(value) = inline.clone() {
                    return Ok(value);
                }
                let Some(next) = arguments.get(index) else {
                    return Err(CurlImportError::new(format!(
                        "The option --{name} needs a value."
                    )));
                };
                index += 1;
                Ok(next.clone())
            };
            apply_long(name, &mut value, &mut parsed)?;
        } else {
            let flags: Vec<char> = token.trim_start_matches('-').chars().collect();
            let mut pos = 0;
            while pos < flags.len() {
                let flag = flags[pos];
                let rest: String = flags[pos + 1..].iter().collect();
                let needs_value = matches!(flag, 'X' | 'H' | 'd' | 'A' | 'm' | 'u' | 'b' | 'F');
                if needs_value {
                    let value = if !rest.is_empty() {
                        rest
                    } else if let Some(next) = arguments.get(index) {
                        index += 1;
                        next.clone()
                    } else {
                        return Err(CurlImportError::new(format!(
                            "The option -{flag} needs a value."
                        )));
                    };
                    apply_short(flag, &value, &mut parsed)?;
                    break;
                }
                apply_short_flag(flag, &mut parsed)?;
                pos += 1;
            }
        }
    }

    build_params(parsed)
}

/// Removes backslash-newline line continuations outside single quotes, as a shell does.
fn strip_line_continuations(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut in_single = false;
    let mut in_double = false;
    let mut index = 0;
    while index < chars.len() {
        let current = chars[index];
        if current == '\'' && !in_double {
            in_single = !in_single;
            out.push(current);
            index += 1;
        } else if current == '"' && !in_single {
            in_double = !in_double;
            out.push(current);
            index += 1;
        } else if current == '\\' && !in_single {
            if chars.get(index + 1) == Some(&'\n') {
                index += 2;
            } else if chars.get(index + 1) == Some(&'\r') && chars.get(index + 2) == Some(&'\n') {
                index += 3;
            } else {
                out.push(current);
                index += 1;
            }
        } else {
            out.push(current);
            index += 1;
        }
    }
    out
}

fn is_curl(program: &str) -> bool {
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    name.eq_ignore_ascii_case("curl") || name.eq_ignore_ascii_case("curl.exe")
}

fn set_url(parsed: &mut Parsed, value: &str) -> Result<(), CurlImportError> {
    if parsed.url.is_some() {
        return Err(CurlImportError::new(
            "The command has more than one URL. Keep one URL in the command.",
        ));
    }
    parsed.url = Some(value.to_owned());
    Ok(())
}

type ValueSource<'a> = dyn FnMut() -> Result<String, CurlImportError> + 'a;

fn apply_long(
    name: &str,
    value: &mut ValueSource<'_>,
    parsed: &mut Parsed,
) -> Result<(), CurlImportError> {
    match name {
        "request" => {
            parsed.method = Some(normalize_method(&value()?)?);
        }
        "header" => add_header(parsed, &value()?)?,
        "data" | "data-ascii" | "data-binary" | "data-raw" => {
            let data = value()?;
            if name != "data-raw" && data.starts_with('@') {
                return Err(CurlImportError::new(
                    "Reading data from a file is not supported. Paste the body text into the \
                     command instead.",
                ));
            }
            parsed.data.push(data);
        }
        "data-urlencode" => {
            let data = value()?;
            if data.starts_with('@') {
                return Err(CurlImportError::new(
                    "Reading data from a file is not supported. Paste the body text into the \
                     command instead.",
                ));
            }
            push_urlencoded(&mut parsed.urlencoded, &data)?;
        }
        "json" => {
            let data = value()?;
            if data.starts_with('@') {
                return Err(CurlImportError::new(
                    "Reading data from a file is not supported. Paste the JSON into the command \
                     instead.",
                ));
            }
            if parsed.json_value.is_some() {
                return Err(CurlImportError::new(
                    "The command has more than one --json option. Keep one JSON body.",
                ));
            }
            parsed.json_value = Some(data);
        }
        "url" => set_url(parsed, &value()?)?,
        "location" => parsed.follow = true,
        "location-trusted" => {
            return Err(CurlImportError::new(
                "The option --location-trusted is not supported because it sends credentials to \
                 other hosts.",
            ));
        }
        "max-redirs" => {
            let raw = value()?;
            parsed.max_redirects = Some(parse_u64("--max-redirs", &raw)?);
        }
        "max-time" => {
            let raw = value()?;
            parsed.timeout_ms = Some(parse_timeout_ms("--max-time", &raw)?);
        }
        "connect-timeout" => {
            let raw = value()?;
            let _ = parse_seconds("--connect-timeout", &raw)?;
        }
        "include" => parsed.include = true,
        "head" => parsed.head = true,
        "get" => parsed.get = true,
        "user-agent" => push_header(parsed, "User-Agent", &value()?),
        "compressed"
        | "silent"
        | "show-error"
        | "verbose"
        | "fail"
        | "fail-with-body"
        | "http1.1"
        | "http2"
        | "http2-prior-knowledge" => {}
        "user" => return Err(auth_option("--user")),
        "cookie" | "cookie-jar" => {
            return Err(CurlImportError::new(
                "Cookies are not supported. Create a credential in ironpipe if the API needs \
                 one, or set a header in the step.",
            ));
        }
        "oauth2-bearer" => return Err(auth_option("--oauth2-bearer")),
        "insecure" => {
            return Err(CurlImportError::new(
                "The option --insecure is not supported. ironpipe always verifies TLS \
                 certificates.",
            ));
        }
        "form" | "form-string" => {
            return Err(CurlImportError::new(
                "Multipart form bodies are not supported. Use a JSON, form, or text body \
                 instead.",
            ));
        }
        "proxy" | "proxy-user" => {
            return Err(CurlImportError::new(
                "Proxy options are not supported. Remove the proxy option from the command.",
            ));
        }
        other => {
            return Err(CurlImportError::new(format!(
                "The option --{other} is not supported. Remove it from the command."
            )));
        }
    }
    Ok(())
}

fn apply_short(flag: char, value: &str, parsed: &mut Parsed) -> Result<(), CurlImportError> {
    match flag {
        'X' => parsed.method = Some(normalize_method(value)?),
        'H' => add_header(parsed, value)?,
        'd' => {
            if value.starts_with('@') {
                return Err(CurlImportError::new(
                    "Reading data from a file is not supported. Paste the body text into the \
                     command instead.",
                ));
            }
            parsed.data.push(value.to_owned());
        }
        'A' => push_header(parsed, "User-Agent", value),
        'm' => parsed.timeout_ms = Some(parse_timeout_ms("-m", value)?),
        'u' => return Err(auth_option("-u")),
        'b' => {
            return Err(CurlImportError::new(
                "Cookies are not supported. Create a credential in ironpipe if the API needs \
                 one, or set a header in the step.",
            ));
        }
        'F' => {
            return Err(CurlImportError::new(
                "Multipart form bodies are not supported. Use a JSON, form, or text body \
                 instead.",
            ));
        }
        other => {
            return Err(CurlImportError::new(format!(
                "The option -{other} is not supported. Remove it from the command."
            )));
        }
    }
    Ok(())
}

fn apply_short_flag(flag: char, parsed: &mut Parsed) -> Result<(), CurlImportError> {
    match flag {
        'L' => parsed.follow = true,
        'i' => parsed.include = true,
        'I' => parsed.head = true,
        'G' => parsed.get = true,
        's' | 'S' | 'v' | 'f' | 'g' => {}
        'k' => {
            return Err(CurlImportError::new(
                "The option -k is not supported. ironpipe always verifies TLS certificates.",
            ));
        }
        other => {
            return Err(CurlImportError::new(format!(
                "The option -{other} is not supported. Remove it from the command."
            )));
        }
    }
    Ok(())
}

fn auth_option(option: &str) -> CurlImportError {
    CurlImportError::new(format!(
        "The option {option} contains credentials, which workflow files never store. Create a \
         credential in ironpipe and choose it in the step instead."
    ))
}

fn normalize_method(method: &str) -> Result<String, CurlImportError> {
    let method = method.trim().to_ascii_uppercase();
    if METHODS.contains(&method.as_str()) {
        Ok(method)
    } else {
        Err(CurlImportError::new(format!(
            "The method {method} is not supported. Choose GET, POST, PUT, PATCH, DELETE, HEAD, or \
             OPTIONS."
        )))
    }
}

fn parse_u64(option: &str, value: &str) -> Result<u64, CurlImportError> {
    value.trim().parse::<u64>().map_err(|_| {
        CurlImportError::new(format!(
            "The option {option} needs a whole number, but it has \"{value}\"."
        ))
    })
}

fn parse_timeout_ms(option: &str, value: &str) -> Result<u64, CurlImportError> {
    let millis = parse_seconds(option, value)?;
    if millis == 0 {
        return Err(CurlImportError::new(format!(
            "The option {option} needs a timeout longer than zero seconds."
        )));
    }
    Ok(millis)
}

fn parse_seconds(option: &str, value: &str) -> Result<u64, CurlImportError> {
    let seconds: f64 = value.trim().parse().map_err(|_| {
        CurlImportError::new(format!(
            "The option {option} needs a number of seconds, but it has \"{value}\"."
        ))
    })?;
    if !seconds.is_finite() || seconds < 0.0 {
        return Err(CurlImportError::new(format!(
            "The option {option} needs a number of seconds that is zero or more."
        )));
    }
    let millis = (seconds * 1000.0).round();
    if millis > 86_400_000.0 {
        return Err(CurlImportError::new(format!(
            "The option {option} is longer than one day. Reduce it."
        )));
    }
    Ok(millis as u64)
}

fn add_header(parsed: &mut Parsed, raw: &str) -> Result<(), CurlImportError> {
    let Some((name, value)) = raw.split_once(':') else {
        return Err(CurlImportError::new(
            "Each header must be written as Name: value.",
        ));
    };
    let name = name.trim();
    if name.is_empty() {
        return Err(CurlImportError::new("A header is missing its name."));
    }
    if reqwest::header::HeaderName::from_bytes(name.as_bytes()).is_err() {
        return Err(CurlImportError::new(format!(
            "The header name \"{name}\" is not valid."
        )));
    }
    let value = value.trim_start_matches([' ', '\t']);
    let lower = name.to_ascii_lowercase();
    if lower == "authorization" || lower == "proxy-authorization" {
        return Err(CurlImportError::new(
            "The command includes an authentication header, which workflow files never store. \
             Create a credential in ironpipe and choose it in the step instead.",
        ));
    }
    if lower == "cookie" {
        return Err(CurlImportError::new(
            "Cookies are not supported. Create a credential in ironpipe if the API needs one, \
             or set a header in the step.",
        ));
    }
    // An empty value removes a header in cURL, so nothing is added to the step.
    if value.is_empty() {
        return Ok(());
    }
    if reqwest::header::HeaderValue::from_str(value).is_err() {
        return Err(CurlImportError::new(format!(
            "The value of the header \"{name}\" is not valid."
        )));
    }
    push_header(parsed, name, value);
    Ok(())
}

fn push_header(parsed: &mut Parsed, name: &str, value: &str) {
    parsed.headers.push((name.to_owned(), value.to_owned()));
}

fn push_urlencoded(pairs: &mut Vec<(String, String)>, raw: &str) -> Result<(), CurlImportError> {
    let Some((name, value)) = raw.split_once('=') else {
        return Err(CurlImportError::new(
            "The option --data-urlencode needs name=value.",
        ));
    };
    pairs.push((name.to_owned(), value.to_owned()));
    Ok(())
}

fn find_header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn try_json(data: &str) -> Option<Value> {
    let trimmed = data.trim_start();
    if !trimmed.starts_with('{') && !trimmed.starts_with('[') {
        return None;
    }
    serde_json::from_str(data).ok()
}

fn form_pairs(data: &str) -> Vec<(String, String)> {
    url::form_urlencoded::parse(data.as_bytes())
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect()
}

fn pairs_json(pairs: &[(String, String)]) -> Value {
    Value::Array(
        pairs
            .iter()
            .map(|(name, value)| json!({ "name": name, "value": value }))
            .collect(),
    )
}

fn build_params(parsed: Parsed) -> Result<Value, CurlImportError> {
    let Some(raw_url) = parsed.url.clone() else {
        return Err(CurlImportError::new(
            "The command has no URL. Add the address to call.",
        ));
    };
    let url = url::Url::parse(&raw_url)
        .map_err(|_| CurlImportError::new("The URL in the command is not valid."))?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err(CurlImportError::new(
            "The URL in the command must start with http:// or https://.",
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(CurlImportError::new(
            "The URL in the command contains a username or password. Create a credential in \
             ironpipe and choose it in the step instead.",
        ));
    }

    let combined_data = if parsed.data.is_empty() {
        None
    } else {
        Some(parsed.data.join("&"))
    };
    let content_type = find_header(&parsed.headers, "content-type").map(str::to_owned);

    let mut query: Vec<(String, String)> = Vec::new();
    let mut body_type = "none";
    let mut body_json = None;
    let mut body_form: Vec<(String, String)> = Vec::new();
    let mut body_text = None;
    let mut content_type_param = String::from("text/plain");

    if parsed.get {
        if let Some(data) = &combined_data {
            query.extend(form_pairs(data));
        }
        query.extend(parsed.urlencoded.iter().cloned());
    } else if let Some(raw_json) = &parsed.json_value {
        let value: Value = serde_json::from_str(raw_json).map_err(|error| {
            CurlImportError::new(format!("The --json value is not valid JSON: {error}"))
        })?;
        body_type = "json";
        body_json = Some(value);
    } else if combined_data.is_some() || !parsed.urlencoded.is_empty() {
        let data = combined_data.unwrap_or_default();
        if !parsed.urlencoded.is_empty() {
            body_type = "form";
            body_form.extend(form_pairs(&data));
            body_form.extend(parsed.urlencoded.iter().cloned());
        } else if let Some(ct) = &content_type {
            if ct.to_ascii_lowercase().contains("json") {
                let value: Value = serde_json::from_str(&data).map_err(|error| {
                    CurlImportError::new(format!("The body is not valid JSON: {error}"))
                })?;
                body_type = "json";
                body_json = Some(value);
            } else if ct.to_ascii_lowercase().contains("x-www-form-urlencoded") {
                body_type = "form";
                body_form = form_pairs(&data);
            } else {
                body_type = "text";
                body_text = Some(data);
                content_type_param = ct.clone();
            }
        } else if let Some(value) = try_json(&data) {
            body_type = "json";
            body_json = Some(value);
        } else if data.contains('=') {
            body_type = "form";
            body_form = form_pairs(&data);
        } else {
            body_type = "text";
            body_text = Some(data);
            content_type_param = "application/x-www-form-urlencoded".to_owned();
        }
    }

    let method = if let Some(method) = parsed.method {
        method
    } else if parsed.head {
        "HEAD".to_owned()
    } else if parsed.get {
        "GET".to_owned()
    } else if body_type != "none" {
        "POST".to_owned()
    } else {
        "GET".to_owned()
    };

    let mut params = Map::new();
    params.insert("method".into(), json!(method));
    params.insert("url".into(), json!(raw_url));
    params.insert("query".into(), pairs_json(&query));
    params.insert("headers".into(), pairs_json(&parsed.headers));
    params.insert("auth_type".into(), json!("none"));
    params.insert("body_type".into(), json!(body_type));
    match body_type {
        "json" => {
            params.insert("body_json".into(), body_json.unwrap_or(Value::Null));
        }
        "form" => {
            params.insert("body_form".into(), pairs_json(&body_form));
        }
        "text" => {
            params.insert("body_text".into(), json!(body_text.unwrap_or_default()));
            params.insert("content_type".into(), json!(content_type_param));
        }
        _ => {}
    }
    params.insert("response_type".into(), json!("auto"));
    params.insert("include_status".into(), json!(parsed.include));
    params.insert("include_headers".into(), json!(parsed.include));
    params.insert("mode".into(), json!("all"));
    params.insert("concurrency".into(), json!(DEFAULT_CONCURRENCY));
    params.insert(
        "timeout_ms".into(),
        json!(parsed.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS)),
    );
    params.insert(
        "redirect".into(),
        json!(if parsed.follow { "follow" } else { "none" }),
    );
    params.insert(
        "max_redirects".into(),
        json!(parsed.max_redirects.unwrap_or(DEFAULT_REDIRECTS)),
    );
    params.insert(
        "max_response_bytes".into(),
        json!(DEFAULT_MAX_RESPONSE_BYTES),
    );
    Ok(Value::Object(params))
}
