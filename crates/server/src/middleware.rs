//! Request limits, origin checks, security headers, and authentication.

use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};

use axum::{
    extract::{
        FromRequestParts, Request, State,
        connect_info::{ConnectInfo, MockConnectInfo},
    },
    http::{
        Extensions, HeaderName, HeaderValue, Method, StatusCode,
        header::{
            CONTENT_SECURITY_POLICY, ORIGIN, REFERRER_POLICY, STRICT_TRANSPORT_SECURITY,
            X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
        },
        request::Parts,
    },
    middleware::Next,
    response::{IntoResponse, Response},
};
use url::Url;

use crate::{auth::authenticate, config::Config, error::ApiError, state::AppState};

/// Name of the request ID header.
pub(crate) const REQUEST_ID_HEADER: &str = "x-request-id";

/// Default content security policy for the editor and API responses.
///
/// Public pages set their own stricter policy; the security header middleware keeps
/// an existing header when one is present.
const DEFAULT_CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'self'; frame-ancestors 'none'; form-action 'self'";

/// Paths under `/api` that are deliberately public.
///
/// Everything else under `/api` requires a session cookie or an API token.
pub(crate) fn is_public_api(method: &Method, path: &str) -> bool {
    ((method == Method::GET || method == Method::POST) && path == "/api/setup")
        || (method == Method::POST && path == "/api/login")
}

fn is_api_path(path: &str) -> bool {
    path == "/api" || path.starts_with("/api/")
}

fn is_safe_method(method: &Method) -> bool {
    matches!(
        *method,
        Method::GET | Method::HEAD | Method::OPTIONS | Method::TRACE
    )
}

/// Requires authentication for every non-public `/api` route and checks the
/// `Origin` of cookie-authenticated state-changing requests.
pub(crate) async fn require_auth(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Response {
    let path = request.uri().path().to_owned();
    let public = is_public_api(request.method(), &path);
    if !is_api_path(&path) || public {
        // Public state-changing routes (setup and login) are still browser
        // endpoints. When a browser sends an Origin, it must match the public
        // URL, so another site cannot drive them through DNS rebinding.
        if public
            && !is_safe_method(request.method())
            && request.headers().contains_key(ORIGIN)
            && let Err(error) = check_origin(state.config(), request.headers())
        {
            return error.into_response();
        }
        return next.run(request).await;
    }
    match authenticate(&state, request.headers()).await {
        Ok(context) => {
            if context.via_cookie()
                && !is_safe_method(request.method())
                && let Err(error) = check_origin(state.config(), request.headers())
            {
                return error.into_response();
            }
            request.extensions_mut().insert(context);
            next.run(request).await
        }
        Err(error) => error.into_response(),
    }
}

/// Checks that a request from a cookie carries the matching `Origin`.
pub(crate) fn check_origin(
    config: &Config,
    headers: &axum::http::HeaderMap,
) -> Result<(), ApiError> {
    let origin = headers.get(ORIGIN).ok_or_else(|| {
        ApiError::forbidden(
            "origin_mismatch",
            "This request needs an Origin header that matches the server address.",
        )
    })?;
    let origin = origin
        .to_str()
        .map_err(|_| ApiError::forbidden("origin_mismatch", "The Origin header is not valid."))?;
    if same_origin(&config.public_url, origin) {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "origin_mismatch",
            format!(
                "Requests from other origins are not allowed. Open ironpipe at {} or set IRONPIPE_PUBLIC_URL to the address you use.",
                config.public_url.as_str()
            ),
        ))
    }
}

fn is_loopback_host(host: Option<&str>) -> bool {
    matches!(host, Some("localhost" | "127.0.0.1" | "[::1]"))
}

/// Whether an `Origin` header value names the same origin as `public_url`.
///
/// `localhost`, `127.0.0.1`, and `[::1]` are treated as the same host when the
/// scheme and port match, so opening the local default server at either loopback
/// name works without loosening checks for real hosts.
pub(crate) fn same_origin(public_url: &Url, origin: &str) -> bool {
    let Ok(parsed) = Url::parse(origin) else {
        return false;
    };
    let same_host = parsed.host_str() == public_url.host_str()
        || (is_loopback_host(parsed.host_str()) && is_loopback_host(public_url.host_str()));
    parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.path() == "/"
        && parsed.query().is_none()
        && parsed.fragment().is_none()
        && parsed.scheme() == public_url.scheme()
        && same_host
        && parsed.port_or_known_default() == public_url.port_or_known_default()
}

/// Adds the standard security headers to every response.
pub(crate) async fn security_headers(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers
        .entry(X_CONTENT_TYPE_OPTIONS)
        .or_insert(HeaderValue::from_static("nosniff"));
    headers
        .entry(X_FRAME_OPTIONS)
        .or_insert(HeaderValue::from_static("DENY"));
    headers
        .entry(REFERRER_POLICY)
        .or_insert(HeaderValue::from_static("no-referrer"));
    headers
        .entry(HeaderName::from_static("permissions-policy"))
        .or_insert(HeaderValue::from_static(
            "camera=(), microphone=(), geolocation=()",
        ));
    headers
        .entry(CONTENT_SECURITY_POLICY)
        .or_insert(HeaderValue::from_static(DEFAULT_CSP));
    if state.config().cookie_secure() {
        headers
            .entry(STRICT_TRANSPORT_SECURITY)
            .or_insert(HeaderValue::from_static(
                "max-age=31536000; includeSubDomains",
            ));
    }
    response
}

/// Returns the client IP recorded by the server, if the request has one.
pub(crate) fn client_ip(extensions: &Extensions) -> Option<IpAddr> {
    extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|info| info.0.ip())
        .or_else(|| {
            extensions
                .get::<MockConnectInfo<SocketAddr>>()
                .map(|info| info.0.ip())
        })
}

/// Extractor for the client IP, or `None` in tests without connection info.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ClientIp(pub(crate) Option<IpAddr>);

impl<S> FromRequestParts<S> for ClientIp
where
    S: Send + Sync,
{
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        Ok(Self(client_ip(&parts.extensions)))
    }
}

impl ClientIp {
    /// A stable key for rate limiting.
    pub(crate) fn limiter_key(self) -> String {
        self.0
            .map(|ip| ip.to_string())
            .unwrap_or_else(|| "unknown".to_owned())
    }

    /// The address to record on a session, if known.
    pub(crate) fn recorded(self) -> Option<String> {
        self.0.map(|ip| ip.to_string())
    }
}

/// Fallback for unknown paths.
pub(crate) async fn not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "not_found",
        "The requested resource was not found.",
    )
}

/// Fallback for unsupported methods on a known path.
pub(crate) async fn method_not_allowed() -> ApiError {
    ApiError::new(
        StatusCode::METHOD_NOT_ALLOWED,
        "method_not_allowed",
        "This method is not allowed for this address.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_setup_and_login_are_public() {
        assert!(is_public_api(&Method::GET, "/api/setup"));
        assert!(is_public_api(&Method::POST, "/api/setup"));
        assert!(is_public_api(&Method::POST, "/api/login"));
        assert!(!is_public_api(&Method::PUT, "/api/setup"));
        assert!(!is_public_api(&Method::DELETE, "/api/setup"));
        assert!(!is_public_api(&Method::GET, "/api/login"));
        assert!(!is_public_api(&Method::GET, "/api/me"));
        assert!(!is_public_api(&Method::POST, "/api/logout"));
        assert!(!is_public_api(&Method::GET, "/api/setup/"));
        assert!(!is_public_api(&Method::GET, "/healthz"));
    }

    #[test]
    fn origins_must_match_scheme_host_and_port() {
        let public = Url::parse("https://ironpipe.example.com").unwrap();
        assert!(same_origin(&public, "https://ironpipe.example.com"));
        assert!(same_origin(&public, "https://ironpipe.example.com:443"));
        assert!(!same_origin(&public, "http://ironpipe.example.com"));
        assert!(!same_origin(&public, "https://evil.example.com"));
        assert!(!same_origin(&public, "https://ironpipe.example.com:8443"));
        assert!(!same_origin(&public, "null"));
        assert!(!same_origin(&public, "https://user@ironpipe.example.com"));
        assert!(!same_origin(&public, "https://ironpipe.example.com/path"));

        let local = Url::parse("http://localhost:7878").unwrap();
        assert!(same_origin(&local, "http://localhost:7878"));
        assert!(same_origin(&local, "http://127.0.0.1:7878"));
        assert!(same_origin(&local, "http://[::1]:7878"));
        assert!(!same_origin(&local, "http://localhost:7879"));
        assert!(!same_origin(&local, "https://127.0.0.1:7878"));
        let public_loopback = Url::parse("http://127.0.0.1:7878").unwrap();
        assert!(same_origin(&public_loopback, "http://localhost:7878"));
    }
}
