use anyhow::{Context, Result, bail};
use reqwest::header::{HeaderMap, RETRY_AFTER};
use reqwest::{RequestBuilder, Response, StatusCode};
use serde::Deserialize;
use std::time::Duration;
use tokio::time::sleep;

const MAX_ATTEMPTS: u32 = 5;
const DEFAULT_RETRY_DELAY: Duration = Duration::from_secs(5);
const MAX_RETRY_DELAY: Duration = Duration::from_secs(60);

#[derive(Deserialize)]
struct RateLimitBody {
    // discord, in seconds
    retry_after: Option<f64>,
    // matrix, in milliseconds
    retry_after_ms: Option<u64>,
}

pub async fn send(request: RequestBuilder, target: &str) -> Result<()> {
    let (client, request) = request.build_split();
    let request = request.map_err(reqwest::Error::without_url)?;

    for _ in 1..MAX_ATTEMPTS {
        let attempt = request.try_clone().context("request cannot be retried")?;
        let response = client
            .execute(attempt)
            .await
            .map_err(reqwest::Error::without_url)?;

        if response.status() != StatusCode::TOO_MANY_REQUESTS {
            return ensure_success(response).await;
        }

        let delay = retry_delay(response).await;
        eprintln!("warning: rate limited by {target}, retrying in {delay:?}");
        sleep(delay).await;
    }

    let response = client
        .execute(request)
        .await
        .map_err(reqwest::Error::without_url)?;

    ensure_success(response).await
}

async fn ensure_success(response: Response) -> Result<()> {
    let status = response.status();

    if status.is_success() {
        return Ok(());
    }

    let body = response.text().await.unwrap_or_default();
    bail!("{status}: {body}")
}

async fn retry_delay(response: Response) -> Duration {
    let delay = match retry_after_header(response.headers()) {
        Some(delay) => delay,
        None => response
            .bytes()
            .await
            .ok()
            .and_then(|body| retry_after_body(&body))
            .unwrap_or(DEFAULT_RETRY_DELAY),
    };

    delay.min(MAX_RETRY_DELAY)
}

fn retry_after_header(headers: &HeaderMap) -> Option<Duration> {
    let value = headers.get(RETRY_AFTER)?.to_str().ok()?;
    Duration::try_from_secs_f64(value.trim().parse().ok()?).ok()
}

fn retry_after_body(body: &[u8]) -> Option<Duration> {
    let body: RateLimitBody = serde_json::from_slice(body).ok()?;

    if let Some(millis) = body.retry_after_ms {
        return Some(Duration::from_millis(millis));
    }

    Duration::try_from_secs_f64(body.retry_after?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::HeaderValue;

    fn headers(retry_after: &'static str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(RETRY_AFTER, HeaderValue::from_static(retry_after));
        headers
    }

    #[test]
    fn header_in_seconds() {
        assert_eq!(
            retry_after_header(&headers("3")),
            Some(Duration::from_secs(3))
        );
        assert_eq!(
            retry_after_header(&headers("0.5")),
            Some(Duration::from_millis(500))
        );
    }

    #[test]
    fn header_without_seconds() {
        assert_eq!(retry_after_header(&HeaderMap::new()), None);
        assert_eq!(
            retry_after_header(&headers("Wed, 09 Dec 2026 21:00:00 GMT")),
            None
        );
        assert_eq!(retry_after_header(&headers("-1")), None);
    }

    #[test]
    fn body_from_matrix() {
        let body = br#"{"errcode": "M_LIMIT_EXCEEDED", "retry_after_ms": 1500}"#;
        assert_eq!(retry_after_body(body), Some(Duration::from_millis(1500)));
    }

    #[test]
    fn body_from_discord() {
        let body =
            br#"{"message": "You are being rate limited.", "retry_after": 0.25, "global": false}"#;
        assert_eq!(retry_after_body(body), Some(Duration::from_millis(250)));
    }

    #[test]
    fn body_without_delay() {
        assert_eq!(
            retry_after_body(br#"{"errcode": "M_LIMIT_EXCEEDED"}"#),
            None
        );
        assert_eq!(retry_after_body(b"<html>slow down</html>"), None);
    }
}
