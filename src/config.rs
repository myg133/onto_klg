use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default = "default_base_iri")]
    pub base_iri: String,
    pub oxigraph: String,
    #[serde(default = "default_query_timeout")]
    pub query_timeout_s: u64,
    #[serde(default = "default_update_timeout")]
    pub update_timeout_s: u64,
    #[serde(default = "default_recall_budget")]
    pub recall_budget_tokens: u64,
}

fn default_schema_version() -> u32 {
    1
}
fn default_base_iri() -> String {
    "urn:onto:".to_string()
}
fn default_query_timeout() -> u64 {
    30
}
fn default_update_timeout() -> u64 {
    120
}
fn default_recall_budget() -> u64 {
    4000
}

impl Config {
    pub fn load(paths: &Paths) -> Result<Self> {
        if !paths.config.exists() {
            return Err(
                Error::new("E_NOT_INITIALIZED", "onto home is not initialized")
                    .hint("run `onto init` first"),
            );
        }
        let text = fs::read_to_string(&paths.config)?;
        let cfg: Config = serde_json::from_str(&text)?;
        if cfg.schema_version != 1 {
            return Err(Error::new(
                "E_SCHEMA_VERSION",
                format!("unsupported config schema_version {}", cfg.schema_version),
            ));
        }
        Ok(cfg)
    }

    pub fn load_or_create(paths: &Paths, exe_override: Option<PathBuf>) -> Result<Self> {
        let mut cfg = if paths.config.exists() {
            Config::load(paths)?
        } else {
            let exe = exe_override
                .clone()
                .or_else(|| {
                    let bundled = paths.home.join("bin").join(if cfg!(windows) {
                        "oxigraph.exe"
                    } else {
                        "oxigraph"
                    });
                    bundled.exists().then_some(bundled)
                })
                .unwrap_or_else(|| PathBuf::from("oxigraph"));
            Config {
                schema_version: 1,
                base_iri: default_base_iri(),
                oxigraph: exe.to_string_lossy().to_string(),
                query_timeout_s: default_query_timeout(),
                update_timeout_s: default_update_timeout(),
                recall_budget_tokens: default_recall_budget(),
            }
        };
        if let Some(exe) = exe_override {
            cfg.oxigraph = exe.to_string_lossy().to_string();
        }
        cfg.save(paths)?;
        Ok(cfg)
    }

    pub fn save(&self, paths: &Paths) -> Result<()> {
        paths.ensure()?;
        let text = serde_json::to_string_pretty(self)?;
        fs::write(&paths.config, text)?;
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct Paths {
    pub home: PathBuf,
    pub store: PathBuf,
    pub db: PathBuf,
    pub lock: PathBuf,
    pub config: PathBuf,
    pub snapshots: PathBuf,
}

impl Paths {
    pub fn resolve(home_override: Option<PathBuf>) -> Result<Self> {
        let home = match home_override {
            Some(p) => p,
            None => match std::env::var_os("ONTO_HOME") {
                Some(p) => PathBuf::from(p),
                None => local_home().unwrap_or(default_home()?),
            },
        };
        let home = absolute(home)?;
        Ok(Self {
            store: home.join("store"),
            db: home.join("kb.sqlite"),
            lock: home.join(".lock"),
            config: home.join("config.json"),
            snapshots: home.join("snapshots"),
            home,
        })
    }

    pub fn ensure(&self) -> Result<()> {
        fs::create_dir_all(&self.home)?;
        fs::create_dir_all(&self.snapshots)?;
        fs::create_dir_all(&self.store)?;
        Ok(())
    }

    pub fn lock(&self) -> Result<HomeLock> {
        self.ensure()?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .open(&self.lock)?;
        fs2::FileExt::lock_exclusive(&file)?;
        Ok(HomeLock { file })
    }
}

pub struct HomeLock {
    file: File,
}

impl Drop for HomeLock {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.file);
    }
}

fn default_home() -> Result<PathBuf> {
    let base = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .ok_or_else(|| {
            Error::new("E_NO_HOME", "cannot determine home directory")
                .hint("set ONTO_HOME or pass --home")
        })?;
    Ok(PathBuf::from(base).join(".onto"))
}

fn local_home() -> Option<PathBuf> {
    let cwd = std::env::current_dir().ok()?;
    let candidate = cwd.join(".onto");
    candidate.is_dir().then_some(candidate)
}

fn absolute(path: PathBuf) -> Result<PathBuf> {
    if path.is_absolute() {
        return Ok(path);
    }
    std::path::absolute(&path)
        .map_err(|e| Error::new("E_PATH", format!("cannot resolve {}: {e}", path.display())))
}

pub fn default_oxigraph_name() -> &'static str {
    if cfg!(windows) {
        "oxigraph.exe"
    } else {
        "oxigraph"
    }
}

pub fn is_executable(path: &Path) -> bool {
    path.is_file()
}
