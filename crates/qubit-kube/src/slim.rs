//! Cluster rows as the browser build receives them on each refresh: without what only one open
//! row needs. A Secret's values, a Helm release's chart, values and manifest, and every object's
//! `managedFields` were most of each refresh (a few hundred Secrets alone ran to tens of MB), so
//! the host leaves them out, marks the row, and the app fetches the whole row
//! (`fetch_full_row`) when someone opens it.

use crate::types::{ClusterSnapshot, ResourceKind, ResourceRow};
use serde_json::{Map, Value};

/// The `raw_json` key that marks a row with parts left out. `ResourceRow::to_yaml` drops it.
pub const SLIM_KEY: &str = "qubit.slim";

/// Every row of `snap` in its slim form.
pub fn slim_snapshot(snap: &mut ClusterSnapshot) {
    for rows in snap.resources.values_mut() {
        for row in rows {
            slim_row(row);
        }
    }
}

/// `row` without its Secret values, Helm payload and `managedFields`, marked if anything went.
pub fn slim_row(row: &mut ResourceRow) {
    let mut cut = false;
    if let Some(meta) = row
        .raw_json
        .get_mut("metadata")
        .and_then(Value::as_object_mut)
    {
        cut |= meta.remove("managedFields").is_some();
    }
    match row.kind {
        ResourceKind::Secrets => {
            for (_, v) in &mut row.kv_data {
                cut |= !v.is_empty();
                v.clear();
            }
            if let Some(obj) = row.raw_json.as_object_mut() {
                for key in ["data", "stringData"] {
                    if let Some(map) = obj.get_mut(key).and_then(Value::as_object_mut) {
                        for v in map.values_mut() {
                            cut = true;
                            *v = Value::String(String::new());
                        }
                    }
                }
            }
        }
        ResourceKind::HelmReleases => {
            if let Some(obj) = row.raw_json.as_object_mut() {
                let mut kept = Map::new();
                for key in ["name", "namespace", "version", "info", "labels"] {
                    if let Some(v) = obj.remove(key) {
                        kept.insert(key.into(), v);
                    }
                }
                if let Some(meta) = obj.get("chart").and_then(|c| c.get("metadata")).cloned() {
                    kept.insert("chart".into(), serde_json::json!({ "metadata": meta }));
                }
                cut |= !obj.is_empty();
                *obj = kept;
            }
        }
        _ => {}
    }
    if cut && let Some(obj) = row.raw_json.as_object_mut() {
        obj.insert(SLIM_KEY.into(), Value::Bool(true));
    }
}

impl ResourceRow {
    /// Whether parts of this row were left out on the way to the browser (see `slim_row`).
    pub fn is_slim(&self) -> bool {
        self.raw_json.get(SLIM_KEY).is_some()
    }

    /// What changes when the object does: its `resourceVersion`, or a Helm release's revision.
    pub fn version_key(&self) -> String {
        let v = self
            .raw_json
            .pointer("/metadata/resourceVersion")
            .or_else(|| self.raw_json.get("version"));
        format!(
            "{}@{}",
            self.uid,
            v.map(Value::to_string).unwrap_or_default()
        )
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// The whole of `row` from the API server. Native rows are never slim, so this is the browser
/// host's half of `fetch_full_row`.
pub async fn fetch_full_row_host(
    context_name: &str,
    is_demo: bool,
    row: ResourceRow,
) -> anyhow::Result<ResourceRow> {
    use anyhow::{Context as _, anyhow};
    use k8s_openapi::api::core::v1::Secret;
    use kube::Api;
    use kube::api::ListParams;

    if is_demo || !row.is_slim() {
        return Ok(row);
    }
    let (client, _) = crate::client::connect_context(context_name).await?;
    let ns = row.namespace.clone().unwrap_or_else(|| "default".into());
    match row.kind {
        ResourceKind::Secrets => {
            let s = Api::<Secret>::namespaced(client, &ns)
                .get(&row.name)
                .await
                .map_err(|e| anyhow!(crate::actions::kube_error_text(&e)))?;
            Ok(crate::client::row_from_secret(&s))
        }
        ResourceKind::HelmReleases => {
            let lp = ListParams::default().labels(&format!("owner=helm,name={}", row.name));
            let secrets = Api::<Secret>::namespaced(client, &ns)
                .list(&lp)
                .await
                .map_err(|e| anyhow!(crate::actions::kube_error_text(&e)))?;
            crate::helm::extract_helm_releases(&secrets.items)
                .into_iter()
                .find(|r| r.name == row.name)
                .with_context(|| format!("Helm release {} is gone", row.name))
        }
        kind => {
            let mut row = row;
            if let Some(ar) = crate::actions::api_resource_for(kind) {
                let api: Api<kube::api::DynamicObject> = if kind.is_namespaced() {
                    Api::namespaced_with(client, &ns, &ar)
                } else {
                    Api::all_with(client, &ar)
                };
                let obj = api
                    .get(&row.name)
                    .await
                    .map_err(|e| anyhow!(crate::actions::kube_error_text(&e)))?;
                row.raw_json = serde_json::to_value(&obj)?;
            } else if let Some(obj) = row.raw_json.as_object_mut() {
                obj.remove(SLIM_KEY);
            }
            Ok(row)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(kind: ResourceKind, raw: Value) -> ResourceRow {
        let mut r = crate::demo::demo_snapshot()
            .rows(ResourceKind::Pods)
            .first()
            .cloned()
            .expect("demo pod");
        r.kind = kind;
        r.raw_json = raw;
        r.kv_data = vec![];
        r
    }

    #[test]
    fn secret_values_go_keys_stay() {
        let mut r = row(
            ResourceKind::Secrets,
            json!({ "metadata": { "name": "s", "resourceVersion": "7" }, "type": "Opaque", "data": { "k": "dmFs" } }),
        );
        r.kv_data = vec![("k".into(), "val".into())];
        slim_row(&mut r);
        assert!(r.is_slim());
        assert_eq!(r.kv_data, vec![("k".to_string(), String::new())]);
        assert_eq!(r.raw_json["data"]["k"], "");
        assert_eq!(r.raw_json["type"], "Opaque");
        assert!(!r.to_yaml(true).contains(SLIM_KEY));
    }

    #[test]
    fn helm_keeps_what_the_table_shows() {
        let mut r = row(
            ResourceKind::HelmReleases,
            json!({ "name": "x", "version": 3, "info": { "status": "deployed" },
                    "chart": { "metadata": { "name": "c" }, "templates": [1, 2] }, "manifest": "---" }),
        );
        slim_row(&mut r);
        assert!(r.is_slim());
        assert_eq!(r.raw_json["chart"], json!({ "metadata": { "name": "c" } }));
        assert!(r.raw_json.get("manifest").is_none());
        assert_eq!(r.raw_json["info"]["status"], "deployed");
    }

    #[test]
    fn untouched_rows_stay_unmarked() {
        let mut r = row(ResourceKind::Pods, json!({ "metadata": { "name": "p" } }));
        slim_row(&mut r);
        assert!(!r.is_slim());
        let mut r = row(
            ResourceKind::Pods,
            json!({ "metadata": { "name": "p", "managedFields": [{}] } }),
        );
        slim_row(&mut r);
        assert!(r.is_slim());
        assert!(r.raw_json["metadata"].get("managedFields").is_none());
    }
}
