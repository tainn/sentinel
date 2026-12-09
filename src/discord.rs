use crate::{ScrapedData, delivery, env_json_list, env_string};
use anyhow::{Context, Result};
use reqwest::Client;
use serde::Serialize;

#[derive(Serialize, Default, Debug)]
pub struct WebhookPayload<'a> {
    pub username: Option<&'a str>,
    pub avatar_url: Option<&'a str>,
    pub content: Option<&'a str>,
    pub tts: Option<bool>,
    pub embeds: Vec<Embed<'a>>,
}

#[derive(Serialize, Default, Debug)]
pub struct Embed<'a> {
    pub author: Option<EmbedAuthor<'a>>,
    pub color: Option<u32>,
    pub title: Option<&'a str>,
    pub url: Option<&'a str>,
    pub description: Option<&'a str>,
    pub fields: Vec<EmbedField<'a>>,
    pub thumbnail: Option<EmbedThumbnail<'a>>,
    pub image: Option<EmbedImage<'a>>,
    pub footer: Option<EmbedFooter<'a>>,
    pub timestamp: Option<&'a str>,
}

#[derive(Serialize, Default, Debug)]
pub struct EmbedAuthor<'a> {
    pub name: Option<&'a str>,
    pub url: Option<&'a str>,
    pub icon_url: Option<&'a str>,
}

#[derive(Serialize, Default, Debug)]
pub struct EmbedField<'a> {
    pub name: Option<&'a str>,
    pub value: Option<&'a str>,
    pub inline: Option<bool>,
}

#[derive(Serialize, Default, Debug)]
pub struct EmbedThumbnail<'a> {
    pub url: Option<&'a str>,
}

#[derive(Serialize, Default, Debug)]
pub struct EmbedImage<'a> {
    pub url: Option<&'a str>,
}

#[derive(Serialize, Default, Debug)]
pub struct EmbedFooter<'a> {
    pub text: Option<&'a str>,
    pub icon_url: Option<&'a str>,
}

pub struct Config {
    username: String,
    avatar: String,
    channels: Vec<String>,
}

impl Config {
    pub fn from_env() -> Result<Option<Self>> {
        let channels = env_json_list("WEBHOOK_CHANNELS")?;

        if channels.is_empty() {
            return Ok(None);
        }

        Ok(Some(Self {
            username: env_string("WEBHOOK_USERNAME", "sentinel"),
            avatar: env_string("WEBHOOK_AVATAR", "https://i.imgur.com/FHLEi2t.png"),
            channels,
        }))
    }
}

pub async fn notify(client: &Client, config: &Config, topic: &ScrapedData) -> Vec<Result<()>> {
    let description = describe(topic);
    let payload = build_payload(config, &description);
    let mut outcomes = Vec::with_capacity(config.channels.len());

    for (index, hook) in config.channels.iter().enumerate() {
        let target = format!("discord webhook #{}", index + 1);
        let request = client.post(hook).json(&payload);
        let outcome = delivery::send(request, &target)
            .await
            .with_context(|| format!("{target} failed"));
        outcomes.push(outcome);
    }

    outcomes
}

fn describe(topic: &ScrapedData) -> String {
    let ScrapedData {
        author_name,
        author_url,
        last_post_url,
        thread_name,
        thread_url,
        ..
    } = topic;

    format!(
        "new [**post**]({last_post_url}) by [{author_name}]({author_url}) in [{thread_name}]({thread_url})"
    )
}

fn build_payload<'a>(config: &'a Config, description: &'a str) -> WebhookPayload<'a> {
    WebhookPayload {
        username: Some(&config.username),
        avatar_url: Some(&config.avatar),
        embeds: vec![Embed {
            description: Some(description),
            color: Some(0),
            ..Default::default()
        }],
        ..Default::default()
    }
}
