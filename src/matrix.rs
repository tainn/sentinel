use crate::{ScrapedData, delivery, env_json_list, env_var};
use anyhow::{Context, Result, anyhow, bail};
use reqwest::{Client, Url};
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const CLIENT_API_PATH: [&str; 3] = ["_matrix", "client", "v3"];

pub struct Config {
    homeserver: Url,
    access_token: String,
    rooms: Vec<String>,
}

#[derive(Serialize)]
struct Message {
    msgtype: &'static str,
    body: String,
    format: &'static str,
    formatted_body: String,
    #[serde(rename = "m.mentions")]
    mentions: EmptyObject,
}

#[derive(Serialize)]
struct EmptyObject {}

impl Config {
    pub fn from_env() -> Result<Option<Self>> {
        let rooms = env_json_list("MATRIX_ROOMS")?;

        if rooms.is_empty() {
            return Ok(None);
        }

        validate_rooms(&rooms)?;

        Ok(Some(Self {
            homeserver: homeserver()?,
            access_token: env_var("MATRIX_ACCESS_TOKEN").context("missing MATRIX_ACCESS_TOKEN")?,
            rooms,
        }))
    }

    fn endpoint(&self, segments: &[&str]) -> Result<Url> {
        let mut url = self.homeserver.clone();

        url.path_segments_mut()
            .map_err(|()| anyhow!("MATRIX_HOMESERVER cannot be a base url"))?
            .pop_if_empty()
            .extend(CLIENT_API_PATH)
            .extend(segments);

        Ok(url)
    }
}

pub async fn join_rooms(client: &Client, config: &Config) {
    for room in &config.rooms {
        let target = format!("matrix room {room}");

        if let Err(e) = join_room(client, config, room, &target).await {
            eprintln!("warning: failed to join {target}: {e:#}");
        }
    }
}

async fn join_room(client: &Client, config: &Config, room: &str, target: &str) -> Result<()> {
    let url = config.endpoint(&["join", room])?;
    let request = client
        .post(url.as_str())
        .bearer_auth(&config.access_token)
        .json(&EmptyObject {});

    delivery::send(request, target).await
}

pub async fn notify(client: &Client, config: &Config, topic: &ScrapedData) -> Vec<Result<()>> {
    let message = build_message(topic);
    let mut outcomes = Vec::with_capacity(config.rooms.len());

    for room in &config.rooms {
        let target = format!("matrix room {room}");
        let outcome = send(client, config, room, &message, &target)
            .await
            .with_context(|| format!("{target} failed"));
        outcomes.push(outcome);
    }

    outcomes
}

async fn send(
    client: &Client,
    config: &Config,
    room: &str,
    message: &Message,
    target: &str,
) -> Result<()> {
    let transaction_id = transaction_id();
    let segments = ["rooms", room, "send", "m.room.message", &transaction_id];
    let url = config.endpoint(&segments)?;
    let request = client
        .put(url.as_str())
        .bearer_auth(&config.access_token)
        .json(message);

    delivery::send(request, target).await
}

fn transaction_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);

    format!("sentinel.{millis}.{count}")
}

fn build_message(topic: &ScrapedData) -> Message {
    let ScrapedData {
        author_name,
        author_url,
        last_post_url,
        thread_name,
        thread_url,
        ..
    } = topic;

    let post_href = escape_html(last_post_url.as_str());
    let author_href = escape_html(author_url.as_str());
    let author = escape_html(author_name);
    let thread_href = escape_html(thread_url.as_str());
    let thread = escape_html(thread_name);

    Message {
        msgtype: "m.notice",
        body: format!("new post by {author_name} in {thread_name}: {last_post_url}"),
        format: "org.matrix.custom.html",
        formatted_body: format!(
            r#"new <a href="{post_href}"><strong>post</strong></a> by <a href="{author_href}">{author}</a> in <a href="{thread_href}">{thread}</a>"#
        ),
        mentions: EmptyObject {},
    }
}

fn escape_html(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());

    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(c),
        }
    }

    escaped
}

fn validate_rooms(rooms: &[String]) -> Result<()> {
    if let Some(room) = rooms.iter().find(|room| !room.starts_with('!')) {
        bail!("MATRIX_ROOMS must contain room ids starting with !, got {room}");
    }

    Ok(())
}

fn homeserver() -> Result<Url> {
    let value = env_var("MATRIX_HOMESERVER").context("missing MATRIX_HOMESERVER")?;
    let url = Url::parse(&value).with_context(|| format!("invalid MATRIX_HOMESERVER: {value}"))?;

    if !matches!(url.scheme(), "http" | "https") {
        bail!("MATRIX_HOMESERVER must be an http or https url: {value}");
    }

    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(homeserver: &str) -> Config {
        Config {
            homeserver: Url::parse(homeserver).unwrap(),
            access_token: String::new(),
            rooms: Vec::new(),
        }
    }

    #[test]
    fn endpoint_appends_encoded_segments() {
        let url = config("https://example.org")
            .endpoint(&["rooms", "!a/b?c:example.org", "send", "m.room.message", "t"])
            .unwrap();

        assert_eq!(
            url.as_str(),
            "https://example.org/_matrix/client/v3/rooms/!a%2Fb%3Fc:example.org/send/m.room.message/t"
        );
    }

    #[test]
    fn endpoint_keeps_homeserver_path_prefix() {
        let url = config("https://example.org/matrix/")
            .endpoint(&["join", "!room"])
            .unwrap();

        assert_eq!(
            url.as_str(),
            "https://example.org/matrix/_matrix/client/v3/join/!room"
        );
    }

    #[test]
    fn message_escapes_scraped_text() {
        let topic = ScrapedData {
            author_name: "<b>me</b>".to_owned(),
            author_url: Url::parse(
                "https://forums.example.org/memberlist.php?mode=viewprofile&u=1",
            )
            .unwrap(),
            last_post_url: Url::parse("https://forums.example.org/viewtopic.php?p=2#p2").unwrap(),
            last_post_id: "p2".to_owned(),
            thread_name: "Tom & \"Jerry\"".to_owned(),
            thread_url: Url::parse("https://forums.example.org/viewtopic.php?t=3").unwrap(),
        };

        let message = build_message(&topic);

        assert_eq!(
            message.body,
            "new post by <b>me</b> in Tom & \"Jerry\": https://forums.example.org/viewtopic.php?p=2#p2"
        );
        assert_eq!(
            message.formatted_body,
            concat!(
                r#"new <a href="https://forums.example.org/viewtopic.php?p=2#p2"><strong>post</strong></a>"#,
                r#" by <a href="https://forums.example.org/memberlist.php?mode=viewprofile&amp;u=1">&lt;b&gt;me&lt;/b&gt;</a>"#,
                r#" in <a href="https://forums.example.org/viewtopic.php?t=3">Tom &amp; &quot;Jerry&quot;</a>"#,
            )
        );
    }

    #[test]
    fn message_serializes_to_matrix_event_content() {
        let message = Message {
            msgtype: "m.notice",
            body: "body".to_owned(),
            format: "org.matrix.custom.html",
            formatted_body: "<b>body</b>".to_owned(),
            mentions: EmptyObject {},
        };

        assert_eq!(
            serde_json::to_value(&message).unwrap(),
            serde_json::json!({
                "msgtype": "m.notice",
                "body": "body",
                "format": "org.matrix.custom.html",
                "formatted_body": "<b>body</b>",
                "m.mentions": {},
            })
        );
    }

    #[test]
    fn transaction_ids_are_unique() {
        assert_ne!(transaction_id(), transaction_id());
    }

    #[test]
    fn rooms_must_be_ids() {
        assert!(validate_rooms(&["!abc:example.org".to_owned(), "!hash".to_owned()]).is_ok());
        assert!(validate_rooms(&["#alias:example.org".to_owned()]).is_err());
    }
}
