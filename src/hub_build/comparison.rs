use serde::Deserialize;
use serde_json::Value;
use std::sync::LazyLock;

// The Node and Worker identities come from the registry at Javis v0.116.0.
static REGISTRY: LazyLock<Registry> = LazyLock::new(|| {
    serde_json::from_str(include_str!("javis-v0.116.0.json")).expect("Pinned Hub build registry")
});

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Registry {
    schema_version: u64,
    components: Components,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Components {
    core: Vec<Release>,
    node_hub: Vec<Release>,
    cloudflare_worker: Vec<Release>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Release {
    revision: u64,
    build_id: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Runtime {
    Rust,
    App,
    Standalone,
    Node,
    Worker,
    Unknown,
}

impl Runtime {
    fn read(runtime: Option<&str>, deployment: Option<&str>) -> Self {
        let runtime = runtime.unwrap_or_default().trim().to_ascii_lowercase();
        match (runtime.as_str(), deployment) {
            ("rust-hub", _) => Self::Rust,
            ("node" | "hub" | "node-hub", Some("app")) => Self::App,
            ("node" | "hub" | "node-hub", Some("standalone")) => Self::Standalone,
            ("node" | "hub" | "node-hub", _) => Self::Node,
            ("worker" | "cloudflare-worker", _) => Self::Worker,
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Condition {
    Unavailable,
    Legacy,
    Unknown,
    Current,
    Older,
    Newer,
    Version,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Build {
    pub(crate) runtime: Runtime,
    pub(crate) condition: Condition,
    pub(crate) version: Option<semver::Version>,
}

impl Build {
    pub(crate) fn unavailable() -> Self {
        Self {
            runtime: Runtime::Unknown,
            condition: Condition::Unavailable,
            version: None,
        }
    }
}

pub(crate) fn read(payload: &Value) -> Build {
    if payload["role"] != "hub" {
        return Build::unavailable();
    }
    let deployment = payload["deployment"].as_str();
    let Some(remote) = payload.get("hubBuild") else {
        return Build {
            runtime: Runtime::read(payload["runtime"].as_str(), deployment),
            condition: Condition::Legacy,
            version: None,
        };
    };
    let runtime = Runtime::read(remote["runtime"].as_str(), deployment);
    let version = (runtime == Runtime::Rust && remote["schemaVersion"].as_u64() == Some(1))
        .then(|| remote["packageVersion"].as_str())
        .flatten()
        .filter(|version| version.len() <= 80)
        .and_then(|version| semver::Version::parse(version).ok());
    let condition = match runtime {
        Runtime::Worker => compare(remote, &REGISTRY.components.cloudflare_worker),
        Runtime::App | Runtime::Standalone | Runtime::Node => {
            compare(remote, &REGISTRY.components.node_hub)
        }
        Runtime::Rust if version.is_some() => Condition::Version,
        _ => Condition::Unknown,
    };
    Build {
        runtime,
        condition,
        version,
    }
}

fn compare(remote: &Value, runtime: &[Release]) -> Condition {
    use std::cmp::Ordering::{Equal, Greater, Less};

    let Some(schema) = remote["schemaVersion"].as_u64().filter(|&n| n > 0) else {
        return Condition::Unknown;
    };
    match schema.cmp(&REGISTRY.schema_version) {
        Less => return Condition::Older,
        Greater => return Condition::Newer,
        Equal => (),
    }
    let order = |field: &str, build: &str, releases: &[Release]| {
        let revision = remote[field].as_u64().filter(|&n| n > 0)?;
        let build_id = remote[build].as_str()?.strip_prefix("sha256:")?;
        if build_id.len() != 64
            || !build_id
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        {
            return None;
        }
        let expected = releases.last()?.revision;
        if revision <= expected
            && !releases.iter().any(|known| {
                known.revision == revision
                    && known.build_id.strip_prefix("sha256:") == Some(build_id)
            })
        {
            return None;
        }
        Some(revision.cmp(&expected))
    };
    match (
        order("coreRevision", "coreBuildId", &REGISTRY.components.core),
        order("runtimeRevision", "runtimeBuildId", runtime),
    ) {
        (Some(Equal), Some(Equal)) => Condition::Current,
        (Some(Less), Some(Less | Equal)) | (Some(Equal), Some(Less)) => Condition::Older,
        (Some(Greater), Some(Greater | Equal)) | (Some(Equal), Some(Greater)) => Condition::Newer,
        _ => Condition::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn health(core: &Release, runtime: &Release) -> Value {
        json!({
            "role": "hub",
            "runtime": "node-hub",
            "deployment": "app",
            "hubBuild": {
                "schemaVersion": 1,
                "runtime": "node-hub",
                "coreRevision": core.revision,
                "coreBuildId": core.build_id,
                "runtimeRevision": runtime.revision,
                "runtimeBuildId": runtime.build_id,
            }
        })
    }

    #[test]
    fn classifies_the_pinned_node_and_worker_builds() {
        let components = &REGISTRY.components;
        let core = components.core.last().unwrap();
        let node = components.node_hub.last().unwrap();
        let worker = components.cloudflare_worker.last().unwrap();
        let mut current = health(core, node);
        assert_eq!(
            (read(&current).runtime, read(&current).condition),
            (Runtime::App, Condition::Current)
        );
        let mut other = health(core, worker);
        other["hubBuild"]["runtime"] = json!("worker");
        assert_eq!(
            (read(&other).runtime, read(&other).condition),
            (Runtime::Worker, Condition::Current)
        );
        let mut old = health(&components.core[0], node);
        assert_eq!(read(&old).condition, Condition::Older);
        old["hubBuild"]["runtimeRevision"] = json!(node.revision + 1);
        assert_eq!(read(&old).condition, Condition::Unknown);
        current["hubBuild"]["runtimeRevision"] = json!(node.revision + 1);
        assert_eq!(read(&current).condition, Condition::Newer);
        current["hubBuild"]["runtimeRevision"] = json!(node.revision);
        current["hubBuild"]["runtimeBuildId"] = json!(core.build_id);
        assert_eq!(read(&current).condition, Condition::Unknown);
    }

    #[test]
    fn a_native_version_never_claims_a_javis_build_match() {
        let native = read(&json!({"role":"hub", "hubBuild":super::super::identity()}));
        assert_eq!(
            (native.runtime, native.condition),
            (Runtime::Rust, Condition::Version)
        );
        assert_eq!(
            native.version.unwrap().to_string(),
            env!("CARGO_PKG_VERSION")
        );
        let missing = read(&json!({"role":"hub", "runtime":"node", "deployment":"standalone"}));
        assert_eq!(
            (missing.runtime, missing.condition),
            (Runtime::Standalone, Condition::Legacy)
        );
        assert_eq!(
            read(&json!({"role":"hub", "hubBuild":null})).condition,
            Condition::Unknown
        );
        assert_eq!(
            read(&json!({"role":"agent"})).condition,
            Condition::Unavailable
        );
    }
}
