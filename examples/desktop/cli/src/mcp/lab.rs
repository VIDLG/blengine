//! Build-time catalog plus explicitly mounted, freshly verified evidence.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::LazyLock,
};

use rmcp::schemars;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use super::{Answer, CliError, process};

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(super) enum Tier {
    Quick,
    Smoke,
    Gate,
    #[default]
    Full,
}

#[derive(Deserialize)]
struct Catalog {
    profiles: Value,
    scenes: Vec<Scene>,
}

#[derive(Deserialize, Serialize)]
struct Scene {
    name: String,
    kind: String,
    role: Option<String>,
    #[serde(skip_serializing)]
    tiers: Vec<Tier>,
}

// Projected by tools.rf.desktop_catalog, not a runtime dependency on the checkout.
static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    serde_json::from_str(include_str!("catalog.json")).expect("validated embedded RF catalog")
});

pub(super) fn scenes(tier: Tier) -> Value {
    let scenes: Vec<_> = CATALOG
        .scenes
        .iter()
        .filter(|row| row.tiers.contains(&tier))
        .collect();
    json!({"tier":tier, "acceptanceTier":tier == Tier::Full, "scenes":scenes})
}

pub(super) fn profiles() -> Value {
    json!({"profiles":CATALOG.profiles, "source":"frozen", "deviceInspected":false})
}

pub(super) struct Lab {
    root: Option<PathBuf>,
    approved: BTreeMap<String, PathBuf>,
    verifier: Semaphore,
}

fn directory(path: &Path) -> Result<PathBuf, CliError> {
    let path =
        std::path::absolute(path).map_err(|_| CliError::Usage("invalid directory".into()))?;
    if !path.is_dir() || path.ancestors().any(|p| p.is_symlink()) {
        return Err(CliError::Usage(
            "expected an existing directory without symlinks".into(),
        ));
    }
    Ok(path)
}

impl Lab {
    pub(super) fn new(root: Option<PathBuf>, entries: Vec<String>) -> Result<Self, CliError> {
        let root = root.as_deref().map(directory).transpose()?;
        if let Some(root) = &root
            && !["pixi.toml", "pixi.lock", "justfile", "tools/rf/evidence.py"]
                .iter()
                .all(|name| root.join(name).is_file())
        {
            return Err(CliError::Usage(
                "--lab-root requires a trusted BLEngine checkout".into(),
            ));
        }
        let mut approved = BTreeMap::new();
        for entry in entries {
            let (alias, path) = entry
                .split_once('=')
                .ok_or_else(|| CliError::Usage("expected ALIAS=DIR".into()))?;
            if alias.len() > 32
                || !alias.starts_with(|c: char| c.is_ascii_alphabetic())
                || !alias
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
                || path.is_empty()
                || approved.contains_key(alias)
            {
                return Err(CliError::Usage(
                    "expected a unique evidence alias and directory".into(),
                ));
            }
            approved.insert(alias.to_owned(), directory(Path::new(path))?);
        }
        Ok(Self {
            root,
            approved,
            verifier: Semaphore::new(1),
        })
    }

    pub(super) fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }

    pub(super) fn runs(&self) -> Value {
        json!({"aliases": self.approved.keys().collect::<Vec<_>>()})
    }

    async fn checked(&self, alias: &str) -> Result<Summary, &'static str> {
        let path = self.approved.get(alias).ok_or("unknown evidence alias")?;
        let raw = process::verify(self.root().ok_or("lab disabled")?, path).await?;
        let summary: Summary =
            serde_json::from_slice(&raw).map_err(|_| "invalid verifier result")?;
        if !summary.valid() {
            return Err("invalid verifier result");
        }
        Ok(summary)
    }

    pub(super) async fn verify(&self, alias: &str) -> Answer {
        let _permit = self.verifier.try_acquire().map_err(|_| "verifier busy")?;
        Ok(json!(self.checked(alias).await?))
    }

    pub(super) async fn compare(&self, before: &str, after: &str) -> Answer {
        let _permit = self.verifier.try_acquire().map_err(|_| "verifier busy")?;
        if !self.approved.contains_key(after) {
            return Err("unknown evidence alias");
        }
        let a = self.checked(before).await?;
        let b = self.checked(after).await?;
        Ok(json!({
            "sameTarget": a.surface == b.surface && a.platform == b.platform,
            "sameOrder": a.scenes == b.scenes,
            "added": b.scenes.iter().filter(|s| !a.scenes.contains(s)).collect::<Vec<_>>(),
            "removed": a.scenes.iter().filter(|s| !b.scenes.contains(s)).collect::<Vec<_>>(),
            "hostGate": "not_assessed"
        }))
    }
}

// Treat the optional external verifier as a data boundary: an unexpected field
// or arbitrary label must not turn into private text in the model context.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Summary {
    surface: String,
    platform: String,
    kind: String,
    scenes: Vec<String>,
    bundle_verified: bool,
    host_gate: String,
}

impl Summary {
    fn valid(&self) -> bool {
        self.bundle_verified
            && self.host_gate == "not_assessed"
            && matches!(self.surface.as_str(), "rn" | "tauri" | "flutter")
            && matches!(self.platform.as_str(), "android" | "ios")
            && matches!(self.kind.as_str(), "scene" | "session")
            && !self.scenes.is_empty()
            && self.scenes.len() <= CATALOG.scenes.len()
            && self
                .scenes
                .iter()
                .all(|name| CATALOG.scenes.iter().any(|s| &s.name == name))
    }
}
