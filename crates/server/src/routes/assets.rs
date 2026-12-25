//! The embedded web editor, with compression, caching, and app-route fallback.

use axum::{
    Router,
    body::Body,
    extract::Path,
    http::{
        HeaderValue, StatusCode,
        header::{CACHE_CONTROL, CONTENT_TYPE},
    },
    response::{IntoResponse, Response},
    routing::get,
};
use rust_embed::{EmbeddedFile, RustEmbed};

use crate::{error::ApiError, state::AppState};

/// Cache policy for Vite's content-hashed assets.
const CACHE_IMMUTABLE: &str = "public, max-age=31536000, immutable";
/// Cache policy for `index.html` and non-hashed files.
const CACHE_REVALIDATE: &str = "no-cache";

/// The built editor. Empty when `web/dist` had not been built.
#[derive(RustEmbed)]
#[folder = "../../web/dist"]
struct WebAssets;

pub(crate) fn router() -> Router<AppState> {
    router_with::<WebAssets, AppState>()
}

fn router_with<A: RustEmbed + 'static, S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route("/", get(index::<A>))
        .route("/{*path}", get(asset::<A>))
}

async fn index<A: RustEmbed + 'static>() -> Response {
    match A::get("index.html") {
        Some(asset) => asset_response("index.html", asset, CACHE_REVALIDATE),
        None => missing_editor(),
    }
}

async fn asset<A: RustEmbed + 'static>(Path(path): Path<String>) -> Response {
    let trimmed = path.trim_start_matches('/');
    if trimmed == "api" || trimmed.starts_with("api/") {
        return ApiError::not_found("page").into_response();
    }
    if let Some(asset) = A::get(trimmed) {
        return asset_response(trimmed, asset, cache_control(trimmed));
    }
    if std::path::Path::new(trimmed).extension().is_some() {
        return ApiError::not_found("file").into_response();
    }
    match A::get("index.html") {
        Some(asset) => asset_response("index.html", asset, CACHE_REVALIDATE),
        None => missing_editor(),
    }
}

fn cache_control(path: &str) -> &'static str {
    if path.starts_with("assets/") {
        CACHE_IMMUTABLE
    } else {
        CACHE_REVALIDATE
    }
}

fn asset_response(path: &str, asset: EmbeddedFile, cache: &'static str) -> Response {
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    let mut response = Response::new(Body::from(asset.data.into_owned()));
    *response.status_mut() = StatusCode::OK;
    let headers = response.headers_mut();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_str(mime.as_ref())
            .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
    );
    headers.insert(CACHE_CONTROL, HeaderValue::from_static(cache));
    response
}

fn missing_editor() -> Response {
    (
        StatusCode::NOT_FOUND,
        [(CONTENT_TYPE, "text/plain; charset=utf-8")],
        "The web editor has not been built. Run bun run --filter web build and rebuild ironpipe.\n",
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use axum::http::{Request, header::ACCEPT_ENCODING};
    use http_body_util::BodyExt;
    use rust_embed::RustEmbed;
    use tower::ServiceExt;
    use tower_http::compression::CompressionLayer;

    use super::*;

    #[derive(RustEmbed)]
    #[folder = "tests/base/fixtures/web"]
    struct TestAssets;

    fn test_router() -> Router {
        router_with::<TestAssets, ()>().layer(CompressionLayer::new())
    }

    async fn get(path: &str, accept_encoding: Option<&str>) -> Response {
        let mut builder = Request::builder().uri(path);
        if let Some(encoding) = accept_encoding {
            builder = builder.header(ACCEPT_ENCODING, encoding);
        }
        let request = builder.body(Body::empty()).expect("request builds");
        test_router()
            .oneshot(request)
            .await
            .expect("router responds")
    }

    async fn body_text(response: Response) -> String {
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("body collects")
            .to_bytes();
        String::from_utf8(bytes.to_vec()).expect("utf8 body")
    }

    #[tokio::test]
    async fn root_serves_index_without_long_cache() {
        let response = get("/", None).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers().get(CONTENT_TYPE).unwrap(), "text/html");
        assert_eq!(response.headers().get(CACHE_CONTROL).unwrap(), "no-cache");
        let text = body_text(response).await;
        assert!(text.contains("test editor"));
    }

    #[tokio::test]
    async fn hashed_assets_are_immutable_and_typed() {
        let response = get("/assets/app-abc123.js", None).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get(CACHE_CONTROL).unwrap(),
            CACHE_IMMUTABLE
        );
        let content_type = response.headers().get(CONTENT_TYPE).unwrap();
        assert!(content_type.to_str().unwrap().contains("javascript"));
        let text = body_text(response).await;
        assert!(text.contains("console.log"));
    }

    #[tokio::test]
    async fn app_routes_fall_back_to_index() {
        for path in ["/workflows", "/editor/123", "/runs/abc", "/settings"] {
            let response = get(path, None).await;
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            let text = body_text(response).await;
            assert!(text.contains("test editor"), "{path}");
        }
    }

    #[tokio::test]
    async fn missing_files_and_api_paths_do_not_get_index() {
        let response = get("/assets/missing.js", None).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);

        let response = get("/api/unknown", None).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let body: serde_json::Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(body["error"]["code"], "not_found");
    }

    #[tokio::test]
    async fn responses_are_compressed_when_accepted() {
        let response = get("/assets/app-abc123.js", Some("gzip")).await;
        assert_eq!(response.status(), StatusCode::OK);
        let encoding = response
            .headers()
            .get(axum::http::header::CONTENT_ENCODING)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("");
        assert!(
            encoding == "gzip" || encoding == "br",
            "expected compressed response, got {encoding:?}"
        );
    }

    #[tokio::test]
    async fn empty_embed_reports_that_the_editor_is_missing() {
        #[derive(RustEmbed)]
        #[folder = "tests/base/fixtures/empty"]
        struct EmptyAssets;

        let response = router_with::<EmptyAssets, ()>()
            .oneshot(
                Request::get("/")
                    .body(Body::empty())
                    .expect("request builds"),
            )
            .await
            .expect("router responds");
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let text = body_text(response).await;
        assert!(text.contains("not been built"));
    }
}
