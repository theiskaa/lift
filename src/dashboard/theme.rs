use super::{Files, HTML};
use anyhow::Result;
use axum::response::Html;
use serde::{Deserialize, Serialize};
use std::fs::File;

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

impl Theme {
    fn load() -> Result<Self> {
        let file = File::open(Files::open()?.dir.join("theme.json"))?;
        Ok(serde_json::from_reader(file)?)
    }

    pub(super) fn save(self) -> Result<()> {
        let dir = Files::open()?.dir;
        let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
        serde_json::to_writer(&mut temp, &self)?;
        temp.persist(dir.join("theme.json"))?;
        Ok(())
    }
}

pub(super) async fn index() -> Html<String> {
    let choice = tokio::task::spawn_blocking(Theme::load)
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();
    let (name, media) = match choice {
        Theme::System => ("system", "(prefers-color-scheme: dark)"),
        Theme::Light => ("light", "not all"),
        Theme::Dark => ("dark", "all"),
    };
    Html(
        HTML.replace("{{theme}}", name)
            .replace("{{dark_media}}", media),
    )
}
