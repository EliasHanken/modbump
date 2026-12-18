//! Minimal Modrinth API v2 client.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use sha1::{Digest, Sha1};
use ureq::Agent;

const API: &str = "https://api.modrinth.com/v2";
const MAX_DOWNLOAD: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, Deserialize)]
pub struct Version {
    pub project_id: String,
    pub version_number: String,
    #[serde(default)]
    pub game_versions: Vec<String>,
    #[serde(default)]
    pub loaders: Vec<String>,
    #[serde(default)]
    pub files: Vec<VersionFile>,
    #[serde(default)]
    pub dependencies: Vec<Dependency>,
}

impl Version {
    /// The file Modrinth marks as primary, or the first one.
    pub fn primary_file(&self) -> Option<&VersionFile> {
        self.files.iter().find(|f| f.primary).or_else(|| self.files.first())
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct VersionFile {
    pub url: String,
    pub filename: String,
    #[serde(default)]
    pub primary: bool,
    pub hashes: HashMap<String, String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Dependency {
    pub project_id: Option<String>,
    pub dependency_type: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Project {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub icon_url: Option<String>,
}

pub struct Client {
    agent: Agent,
}

impl Client {
    pub fn new() -> Self {
        let agent: Agent = Agent::config_builder()
            .user_agent(concat!("modbump/", env!("CARGO_PKG_VERSION")))
            .timeout_global(Some(Duration::from_secs(120)))
            .build()
            .into();
        Self { agent }
    }

    /// Which of these sha1 hashes Modrinth knows, and the version each belongs to.
    pub fn identify(&self, sha1s: &[String]) -> Result<HashMap<String, Version>> {
        if sha1s.is_empty() {
            return Ok(HashMap::new());
        }
        let body = serde_json::json!({ "hashes": sha1s, "algorithm": "sha1" });
        let resp = self
            .agent
            .post(format!("{API}/version_files"))
            .send_json(&body)
            .context("asking Modrinth to identify mod files")?;
        Ok(resp.into_body().read_json()?)
    }

    /// For each hash, the newest version of the same project matching the loader and game versions.
    pub fn latest_for(
        &self,
        sha1s: &[String],
        loader: &str,
        game_versions: &[String],
    ) -> Result<HashMap<String, Version>> {
        if sha1s.is_empty() {
            return Ok(HashMap::new());
        }
        let body = serde_json::json!({
            "hashes": sha1s,
            "algorithm": "sha1",
            "loaders": [loader],
            "game_versions": game_versions,
        });
        let resp = self
            .agent
            .post(format!("{API}/version_files/update"))
            .send_json(&body)
            .context("asking Modrinth for updated versions")?;
        Ok(resp.into_body().read_json()?)
    }

    /// Versions of a project for the given loader and game versions, newest first.
    pub fn project_versions(
        &self,
        project_id: &str,
        loader: &str,
        game_versions: &[String],
    ) -> Result<Vec<Version>> {
        let resp = self
            .agent
            .get(format!("{API}/project/{project_id}/version"))
            .query("loaders", serde_json::to_string(&[loader])?)
            .query("game_versions", serde_json::to_string(game_versions)?)
            .call()
            .with_context(|| format!("listing versions of {project_id}"))?;
        Ok(resp.into_body().read_json()?)
    }

    pub fn projects(&self, ids: &[String]) -> Result<Vec<Project>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let resp = self
            .agent
            .get(format!("{API}/projects"))
            .query("ids", serde_json::to_string(ids)?)
            .call()
            .context("fetching mod names")?;
        Ok(resp.into_body().read_json()?)
    }

    /// Download a file and check it against Modrinth's sha1.
    pub fn download(&self, file: &VersionFile) -> Result<Vec<u8>> {
        let mut resp = self
            .agent
            .get(&file.url)
            .call()
            .with_context(|| format!("downloading {}", file.filename))?;
        let bytes = resp
            .body_mut()
            .with_config()
            .limit(MAX_DOWNLOAD)
            .read_to_vec()
            .with_context(|| format!("downloading {}", file.filename))?;
        if let Some(expected) = file.hashes.get("sha1") {
            let actual = sha1_hex(&bytes);
            if !actual.eq_ignore_ascii_case(expected) {
                bail!("{}: checksum mismatch (got {actual}, expected {expected})", file.filename);
            }
        }
        Ok(bytes)
    }

    pub fn get_json(&self, url: &str) -> Result<serde_json::Value> {
        Ok(self.agent.get(url).call()?.into_body().read_json()?)
    }

    pub fn get_text(&self, url: &str) -> Result<String> {
        Ok(self.agent.get(url).call()?.into_body().read_to_string()?)
    }
}

pub fn sha1_hex(bytes: &[u8]) -> String {
    hex::encode(Sha1::digest(bytes))
}
