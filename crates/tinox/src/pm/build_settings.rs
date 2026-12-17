//! Build-time TOML tables. Resolve paths and invoke tools only for the selected root project.
use serde::{de::Error, Deserialize, Deserializer};

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DockerConfig {
    #[serde(deserialize_with = "ports")]
    pub ports: Vec<u16>,
    pub image: Option<String>,
    pub base: Option<String>,
    pub extra_packages: Vec<String>,
    pub builder: Option<String>,
    pub uid: Option<u32>,
    pub include: Vec<String>,
}

fn ports<'de, D: Deserializer<'de>>(de: D) -> Result<Vec<u16>, D::Error> {
    let ports = Vec::<u16>::deserialize(de)?;
    if ports.contains(&0) {
        return Err(D::Error::custom("expected container ports from 1 to 65535"));
    }
    Ok(ports)
}

/// Missing lists inherit project settings in test mode. An explicit empty list
/// clears the inherited setting.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeSettings {
    pub libs: Option<Vec<String>>,
    pub lib_dirs: Option<Vec<String>>,
    pub rpath: Option<Vec<String>>,
    pub pkg_config: Option<Vec<String>>,
    pub objects: Option<Vec<String>>,
    pub sources: Option<Vec<String>>,
    pub cflags: Option<Vec<String>>,
    pub test: Option<Box<NativeSettings>>,
}
