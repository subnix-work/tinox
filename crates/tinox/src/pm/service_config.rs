//! Typed service sections of tinox.toml. All paths belong to the selected manifest.
use serde::{de::Error, Deserialize, Deserializer};
use std::path::PathBuf;

#[derive(Debug, Deserialize)]
pub struct DbConfig {
    #[serde(deserialize_with = "driver")]
    pub driver: String,
    #[serde(default)]
    pub url: String,
    #[serde(default = "default_pool", deserialize_with = "pool_size")]
    pub pool: usize,
    pub changelog: Option<String>,
    #[serde(default)]
    pub migrate_on_startup: bool,
    #[serde(default)]
    pub migrate_on_test: bool,
    // Set by read_manifest, never taken from the file.
    #[serde(skip)]
    pub root: PathBuf,
}

fn driver<'de, D: Deserializer<'de>>(de: D) -> Result<String, D::Error> {
    let name = String::deserialize(de)?;
    match name.as_str() {
        "sqlite" | "postgres" | "mysql" => Ok(name),
        _ => Err(D::Error::custom("expected sqlite, postgres or mysql")),
    }
}

fn default_pool() -> usize {
    5
}

fn pool_size<'de, D: Deserializer<'de>>(de: D) -> Result<usize, D::Error> {
    let size = usize::deserialize(de)?;
    if size == 0 {
        return Err(D::Error::custom("pool must be a positive integer"));
    }
    Ok(size)
}

#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct Metrics {
    pub enabled: bool,
    #[serde(deserialize_with = "metrics_path")]
    pub path: String,
}

impl Default for Metrics {
    fn default() -> Self {
        Self {
            enabled: false,
            path: "/metrics".into(),
        }
    }
}

fn metrics_path<'de, D: Deserializer<'de>>(de: D) -> Result<String, D::Error> {
    let path = String::deserialize(de)?;
    if !path.starts_with('/') || path.chars().any(char::is_control) {
        return Err(D::Error::custom(
            "expected a path starting with / and no control characters",
        ));
    }
    Ok(path)
}

#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct Startup {
    pub banner: bool,
}

impl Default for Startup {
    fn default() -> Self {
        Self { banner: true }
    }
}

#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct DevConfig {
    pub enabled: bool,
    #[serde(deserialize_with = "dev_port")]
    pub port: u16,
    pub devui_image: Option<String>,
}

impl Default for DevConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: 9090,
            devui_image: None,
        }
    }
}

fn dev_port<'de, D: Deserializer<'de>>(de: D) -> Result<u16, D::Error> {
    let port = u16::deserialize(de)?;
    if port == 0 {
        return Err(D::Error::custom("expected a port from 1 to 65535"));
    }
    Ok(port)
}
