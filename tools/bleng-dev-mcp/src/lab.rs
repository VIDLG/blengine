//! Build-time catalog plus explicitly mounted, freshly verified evidence.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::LazyLock,
};

use bleng_mcp::{Fault, McpError};
use rmcp::schemars;
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;

use super::process;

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
    profiles: Vec<Profile>,
    scenes: Vec<Scene>,
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
struct Profile {
    profile: String,
    roles: Vec<String>,
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
struct Scene {
    name: String,
    kind: String,
    role: Option<String>,
    #[serde(skip_serializing)]
    #[schemars(skip)]
    tiers: Vec<Tier>,
}

// Projected by tools.rf.desktop_catalog, not a runtime dependency on the checkout.
static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    serde_json::from_str(include_str!("catalog.json")).expect("validated embedded RF catalog")
});

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct SceneList {
    tier: Tier,
    acceptance_tier: bool,
    scenes: Vec<&'static Scene>,
}

pub(super) fn scenes(tier: Tier) -> SceneList {
    SceneList {
        tier,
        acceptance_tier: tier == Tier::Full,
        scenes: CATALOG
            .scenes
            .iter()
            .filter(|row| row.tiers.contains(&tier))
            .collect(),
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProfileList {
    profiles: &'static [Profile],
    source: &'static str,
    device_inspected: bool,
}

pub(super) fn profiles() -> ProfileList {
    ProfileList {
        profiles: &CATALOG.profiles,
        source: "frozen",
        device_inspected: false,
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub(super) struct RunList {
    aliases: Vec<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct Comparison {
    same_target: bool,
    same_order: bool,
    added: Vec<String>,
    removed: Vec<String>,
    host_gate: HostGate,
}

pub(super) struct Lab {
    root: Option<PathBuf>,
    approved: BTreeMap<String, PathBuf>,
    verifier: Semaphore,
}

fn directory(path: &Path) -> Result<PathBuf, McpError> {
    let path =
        std::path::absolute(path).map_err(|_| McpError::Usage("invalid directory".into()))?;
    if !path.is_dir() || path.ancestors().any(|p| p.is_symlink()) {
        return Err(McpError::Usage(
            "expected an existing directory without symlinks".into(),
        ));
    }
    Ok(path)
}

impl Lab {
    pub(super) fn new(root: Option<PathBuf>, entries: Vec<String>) -> Result<Self, McpError> {
        let root = root.as_deref().map(directory).transpose()?;
        if let Some(root) = &root
            && !["pixi.toml", "pixi.lock", "justfile", "tools/rf/evidence.py"]
                .iter()
                .all(|name| root.join(name).is_file())
        {
            return Err(McpError::Usage(
                "--lab-root requires a trusted BLEngine checkout".into(),
            ));
        }
        let mut approved = BTreeMap::new();
        for entry in entries {
            let (alias, path) = entry
                .split_once('=')
                .ok_or_else(|| McpError::Usage("expected ALIAS=DIR".into()))?;
            if alias.len() > 32
                || !alias.starts_with(|c: char| c.is_ascii_alphabetic())
                || !alias
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
                || path.is_empty()
                || approved.contains_key(alias)
            {
                return Err(McpError::Usage(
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

    pub(super) fn runs(&self) -> RunList {
        RunList {
            aliases: self.approved.keys().cloned().collect(),
        }
    }

    fn path(&self, alias: &str) -> Result<&Path, Fault> {
        self.approved
            .get(alias)
            .map(PathBuf::as_path)
            .ok_or_else(|| Fault::new("unknown_alias", "unknown evidence alias"))
    }

    fn permit(&self) -> Result<tokio::sync::SemaphorePermit<'_>, Fault> {
        self.verifier
            .try_acquire()
            .map_err(|_| Fault::new("verifier_busy", "verifier busy"))
    }

    async fn checked(&self, path: &Path) -> Result<Summary, Fault> {
        let root = self
            .root()
            .ok_or_else(|| Fault::new("lab_disabled", "lab disabled"))?;
        Summary::parse(&process::verify(root, path).await?)
    }

    pub(super) async fn verify(&self, alias: &str) -> Result<Summary, Fault> {
        let _permit = self.permit()?;
        self.checked(self.path(alias)?).await
    }

    pub(super) async fn compare(&self, before: &str, after: &str) -> Result<Comparison, Fault> {
        let _permit = self.permit()?;
        let (before, after) = (self.path(before)?, self.path(after)?);
        let a = self.checked(before).await?;
        let b = self.checked(after).await?;
        Ok(Comparison {
            same_target: a.surface == b.surface && a.platform == b.platform,
            same_order: a.scenes == b.scenes,
            added: b
                .scenes
                .iter()
                .filter(|s| !a.scenes.contains(s))
                .cloned()
                .collect(),
            removed: a
                .scenes
                .iter()
                .filter(|s| !b.scenes.contains(s))
                .cloned()
                .collect(),
            host_gate: HostGate::NotAssessed,
        })
    }
}

// Treat the optional external verifier as a data boundary: an unexpected field
// or arbitrary label must not turn into private text in the model context.
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Summary {
    surface: Surface,
    platform: Platform,
    kind: Kind,
    scenes: Vec<String>,
    bundle_verified: bool,
    host_gate: HostGate,
}

#[derive(Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Surface {
    Rn,
    Tauri,
    Flutter,
}

#[derive(Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Platform {
    Android,
    Ios,
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Scene,
    Session,
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
enum HostGate {
    #[serde(rename = "not_assessed")]
    NotAssessed,
}

impl Summary {
    fn parse(raw: &[u8]) -> Result<Self, Fault> {
        let invalid = || Fault::new("invalid_summary", "invalid verifier result");
        let summary: Self = serde_json::from_slice(raw).map_err(|_| invalid())?;
        if !summary.bundle_verified
            || summary.scenes.is_empty()
            || summary.scenes.len() > CATALOG.scenes.len()
            || summary
                .scenes
                .iter()
                .any(|name| !CATALOG.scenes.iter().any(|s| &s.name == name))
        {
            return Err(invalid());
        }
        Ok(summary)
    }
}

#[test]
fn catalog_exposes_only_the_selected_tier_and_frozen_roles() {
    let full = serde_json::to_value(scenes(Tier::Full)).unwrap();
    assert_eq!(full["acceptanceTier"], true);
    assert!(full["scenes"][0]["name"].is_string());
    assert!(full["scenes"][0].get("tiers").is_none());
    assert!(!scenes(Tier::Quick).acceptance_tier);
    let frozen = serde_json::to_value(profiles()).unwrap();
    assert_eq!(frozen["deviceInspected"], false);
    assert!(frozen["profiles"][0]["roles"].is_array());
}

#[test]
fn verifier_summary_rejects_private_or_unverified_fields() {
    use serde_json::json;

    let valid = json!({
        "surface": "rn", "platform": "ios", "kind": "scene",
        "scenes": [&CATALOG.scenes[0].name], "bundleVerified": true, "hostGate": "not_assessed"
    });
    let parse = |v: &serde_json::Value| Summary::parse(&serde_json::to_vec(v).unwrap());
    let summary = parse(&valid).ok().unwrap();
    assert_eq!(serde_json::to_value(summary).unwrap(), valid);
    for (key, value) in [
        ("path", json!("private")),
        ("surface", json!("private")),
        ("scenes", json!(["private"])),
        ("scenes", json!([])),
        ("bundleVerified", json!(false)),
        ("hostGate", json!("passed")),
    ] {
        let mut invalid = valid.clone();
        invalid[key] = value;
        assert!(parse(&invalid).is_err(), "accepted invalid {key}");
    }
}
