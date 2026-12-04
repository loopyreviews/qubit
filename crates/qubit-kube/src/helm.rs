//! Native Rust Helm v3 release decoder directly from `sh.helm.release.v1.*` Kubernetes secrets.
//! Zero external `helm` binary calls required — decodes hundreds of releases in <5ms.

use crate::types::{ResourceKind, ResourceRow, format_age};
use base64::Engine;
use chrono::{DateTime, Utc};
use flate2::read::GzDecoder;
use k8s_openapi::api::core::v1::Secret;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::io::Read;

#[derive(Debug, Deserialize)]
struct HelmReleasePayload {
    name: Option<String>,
    namespace: Option<String>,
    version: Option<i64>,
    info: Option<HelmInfo>,
    chart: Option<HelmChart>,
}

#[derive(Debug, Deserialize)]
struct HelmInfo {
    status: Option<String>,
    last_deployed: Option<String>,
    description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct HelmChart {
    metadata: Option<HelmChartMeta>,
}

#[derive(Debug, Deserialize)]
struct HelmChartMeta {
    name: Option<String>,
    version: Option<String>,
    #[serde(rename = "appVersion")]
    app_version: Option<String>,
}

/// Decode a single Helm v3 secret `data["release"]` payload (double base64 + optional gzip).
pub fn decode_release_bytes(raw_secret_bytes: &[u8]) -> Option<serde_json::Value> {
    // Kubernetes Secret ByteString is already once-decoded by k8s-openapi; Helm v3 base64-encodes
    // the gzipped JSON again inside `data.release`.
    let inner_b64 = std::str::from_utf8(raw_secret_bytes).ok()?.trim();
    let gz_bytes = base64::engine::general_purpose::STANDARD
        .decode(inner_b64)
        .ok()?;
    let json_bytes = if gz_bytes.len() >= 2 && gz_bytes[0] == 0x1f && gz_bytes[1] == 0x8b {
        let mut decoder = GzDecoder::new(&gz_bytes[..]);
        let mut out = Vec::new();
        decoder.read_to_end(&mut out).ok()?;
        out
    } else {
        gz_bytes
    };
    serde_json::from_slice(&json_bytes).ok()
}

/// Extract the latest revision of every Helm v3 release from a list of Kubernetes Secrets.
pub fn extract_helm_releases(secrets: &[Secret]) -> Vec<ResourceRow> {
    let mut latest: BTreeMap<(String, String), (i64, ResourceRow)> = BTreeMap::new();

    for sec in secrets {
        if sec.type_.as_deref() != Some("helm.sh/release.v1") {
            continue;
        }
        let Some(data) = sec.data.as_ref() else {
            continue;
        };
        let Some(raw) = data.get("release") else {
            continue;
        };
        let Some(json) = decode_release_bytes(&raw.0) else {
            continue;
        };
        let Ok(payload) = serde_json::from_value::<HelmReleasePayload>(json.clone()) else {
            continue;
        };

        let ns = payload
            .namespace
            .or_else(|| sec.metadata.namespace.clone())
            .unwrap_or_else(|| "default".into());
        let name = payload
            .name
            .or_else(|| sec.metadata.name.clone())
            .unwrap_or_else(|| "unknown".into());
        let rev = payload.version.unwrap_or(1);

        let status = payload
            .info
            .as_ref()
            .and_then(|i| i.status.clone())
            .unwrap_or_else(|| "unknown".into());
        let desc = payload
            .info
            .as_ref()
            .and_then(|i| i.description.clone())
            .unwrap_or_default();
        let updated_dt = payload
            .info
            .as_ref()
            .and_then(|i| i.last_deployed.as_deref())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.with_timezone(&Utc));
        let (age, ts) = format_age(updated_dt);

        let chart_meta = payload.chart.as_ref().and_then(|c| c.metadata.as_ref());
        let chart_label = match (
            chart_meta.and_then(|m| m.name.as_deref()),
            chart_meta.and_then(|m| m.version.as_deref()),
        ) {
            (Some(cn), Some(cv)) => format!("{cn}-{cv}"),
            (Some(cn), None) => cn.to_string(),
            _ => "—".into(),
        };
        let app_ver = chart_meta
            .and_then(|m| m.app_version.clone())
            .unwrap_or_else(|| "—".into());

        let key = (ns.clone(), name.clone());
        let keep = latest.get(&key).map(|(r, _)| rev > *r).unwrap_or(true);
        if keep {
            let uid = sec
                .metadata
                .uid
                .clone()
                .unwrap_or_else(|| format!("helm-{ns}-{name}-v{rev}"));
            let row = ResourceRow {
                uid,
                kind: ResourceKind::HelmReleases,
                name,
                namespace: Some(ns.clone()),
                status: status.clone(),
                subtitle: desc,
                age: age.clone(),
                created_ts: ts,
                cells: vec![ns, chart_label, app_ver, rev.to_string(), status, age],
                usage: None,
                labels: sec
                    .metadata
                    .labels
                    .clone()
                    .unwrap_or_default()
                    .into_iter()
                    .collect(),
                annotations: Vec::new(),
                containers: Vec::new(),
                conditions: Vec::new(),
                kv_data: Vec::new(),
                is_secret: false,
                replicas_desired: None,
                replicas_ready: None,
                owner: None,
                event_message: None,
                crd_meta: None,
                raw_json: json,
            };
            latest.insert(key, (rev, row));
        }
    }

    latest.into_values().map(|(_, row)| row).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use std::io::Write;

    #[test]
    fn decodes_gzipped_helm_v3_release() {
        let payload = br#"{"name":"ingress-nginx","namespace":"ingress","version":4,"info":{"status":"deployed"},"chart":{"metadata":{"name":"ingress-nginx","version":"4.11.3","appVersion":"1.11.3"}}}"#;
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(payload).unwrap();
        let compressed = gz.finish().unwrap();
        let encoded = base64::engine::general_purpose::STANDARD.encode(compressed);
        let decoded = decode_release_bytes(encoded.as_bytes()).unwrap();
        assert_eq!(decoded["name"], "ingress-nginx");
        assert_eq!(decoded["version"], 4);
    }
}
