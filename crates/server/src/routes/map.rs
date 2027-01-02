use crate::auth::{require_operator, Claims};
use crate::error::{ApiResult, AppError};
use crate::routes::agents::{audit, AgentRow};
use crate::state::{get_setting, SharedState};
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::{Extension, Json};
use openendpoint_common::DeviceLocation;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::FromRow;
use std::net::IpAddr;

#[derive(Debug, FromRow, Serialize)]
pub struct MapDeviceRow {
    pub id: String,
    pub name: String,
    pub hostname: String,
    pub os: String,
    pub arch: String,
    pub version: String,
    pub disabled: bool,
    pub last_seen: Option<i64>,
    pub last_ip: String,
    pub connected_via: String,
    pub organization: String,
    pub location: String,
    pub department: String,
    pub assigned_user: String,
    pub category: String,
    pub last_lat: Option<f64>,
    pub last_lng: Option<f64>,
    pub location_accuracy_m: Option<f64>,
    pub location_source: String,
    pub location_label: String,
    pub location_isp: String,
    pub location_updated_at: Option<i64>,
    pub is_missing: bool,
    pub missing_note: String,
    pub missing_marked_at: Option<i64>,
    pub battery_pct: Option<f64>,
}

#[derive(Debug, FromRow, Serialize)]
pub struct LocationHistoryRow {
    pub id: i64,
    pub lat: f64,
    pub lng: f64,
    pub accuracy_m: Option<f64>,
    pub source: String,
    pub label: String,
    pub ip: String,
    pub isp: String,
    pub ts: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeoIpResult {
    pub lat: f64,
    pub lng: f64,
    pub label: String,
    pub isp: String,
}

/// Returns true only for globally routable public IPs (skips LAN / loopback / CGNAT).
pub fn is_public_ip(ip_str: &str) -> bool {
    let Ok(ip) = ip_str.trim().parse::<IpAddr>() else {
        return false;
    };
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_unspecified()
                || v4.is_multicast()
                // CGNAT 100.64.0.0/10
                || (o[0] == 100 && (o[1] & 0xC0) == 64))
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                // ULA fc00::/7 and link-local fe80::/10
                || (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xffc0) == 0xfe80)
        }
    }
}

/// Returns true if two IPv4 addresses sit in the same /16 (catches non-RFC1918 office LANs like 172.10.x.x).
fn same_ipv4_slash16(a: IpAddr, b: IpAddr) -> bool {
    match (a, b) {
        (IpAddr::V4(va), IpAddr::V4(vb)) => {
            let oa = va.octets();
            let ob = vb.octets();
            oa[0] == ob[0] && oa[1] == ob[1]
        }
        _ => false,
    }
}

fn parse_url_ip(raw: &str) -> Option<IpAddr> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let after_scheme = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(trimmed);
    let authority = after_scheme.split('/').next().unwrap_or(after_scheme);
    let host = if let Some(rest) = authority.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or(authority)
    };
    host.parse().ok()
}

/// Returns true only when `ip_str` is genuinely a public Internet IP — excluding RFC1918/CGNAT,
/// direct LAN peers sharing the server's non-RFC1918 subnet (e.g. 172.10.10.x), and the agent's own NIC IPs.
pub async fn is_geolocatable_public_ip(
    state: &SharedState,
    ip_str: &str,
    from_proxy: bool,
    host_ip: Option<IpAddr>,
    connected_via: &str,
    agent_macs: Option<&Value>,
) -> bool {
    if !is_public_ip(ip_str) {
        return false;
    }
    let Ok(client_ip) = ip_str.trim().parse::<IpAddr>() else {
        return false;
    };

    // If direct (no reverse-proxy forwarded IP) and the client shares the server's Host IP /16,
    // it is a local LAN peer (even if the LAN uses a non-RFC1918 range like 172.10.10.0/24).
    if !from_proxy {
        if let Some(hip) = host_ip {
            if same_ipv4_slash16(client_ip, hip) {
                return false;
            }
        }
    }

    // If connected via plain HTTP (typical local LAN), also compare against configured server_url IP.
    if connected_via != "https" {
        for key in ["server_url", "public_server_url"] {
            if let Ok(Some(val)) = get_setting(state, key).await {
                if let Some(sip) = parse_url_ip(&val) {
                    if same_ipv4_slash16(client_ip, sip) {
                        return false;
                    }
                }
            }
        }
    }

    // If the client IP matches one of the agent's own reported local NIC IPs and is not via HTTPS proxy, treat as LAN.
    if !from_proxy {
        if let Some(arr) = agent_macs.and_then(|v| v.as_array()) {
            for entry in arr {
                if let Some(nic_ip) = entry.get("ip").and_then(|x| x.as_str()) {
                    if nic_ip.trim() == ip_str.trim() {
                        return false;
                    }
                }
            }
        }
    }

    true
}

/// 100% free reverse geocoding for GPS / Wi-Fi fixes (OpenStreetMap Nominatim -> BigDataCloud fallback),
/// cached for 7 days in Redis rounded to ~110 m so Nominatim rate limits are always respected.
pub async fn reverse_geocode(state: &SharedState, lat: f64, lng: f64) -> Option<String> {
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lng) {
        return None;
    }
    let cache_key = format!("oe:revgeo:{lat:.3}:{lng:.3}");
    if let Some(cached) = state.cache.get_json::<String>(&cache_key).await {
        if !cached.is_empty() {
            return Some(cached);
        }
    }

    // 1) OpenStreetMap Nominatim (free, no key)
    let nom_url = format!(
        "https://nominatim.openstreetmap.org/reverse?format=jsonv2&lat={lat:.5}&lon={lng:.5}&zoom=10&accept-language=en"
    );
    if let Ok(res) = state
        .http
        .get(&nom_url)
        .header(
            "User-Agent",
            format!(
                "openendpoint/{} (https://github.com/calz-openslops/openendpoint)",
                env!("CARGO_PKG_VERSION")
            ),
        )
        .timeout(std::time::Duration::from_secs(6))
        .send()
        .await
    {
        if res.status().is_success() {
            if let Ok(v) = res.json::<Value>().await {
                if let Some(addr) = v.get("address") {
                    let city = addr
                        .get("city")
                        .or_else(|| addr.get("town"))
                        .or_else(|| addr.get("village"))
                        .or_else(|| addr.get("municipality"))
                        .or_else(|| addr.get("state_district"))
                        .or_else(|| addr.get("county"))
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .trim();
                    let state_name = addr
                        .get("state")
                        .or_else(|| addr.get("region"))
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .trim();
                    let country = addr
                        .get("country")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .trim();
                    let mut parts: Vec<&str> = Vec::new();
                    if !city.is_empty() {
                        parts.push(city);
                    }
                    if !state_name.is_empty() && !state_name.eq_ignore_ascii_case(city) {
                        parts.push(state_name);
                    }
                    if !country.is_empty() {
                        parts.push(country);
                    }
                    if !parts.is_empty() {
                        let label = parts.join(", ");
                        state.cache.set_json(&cache_key, &label, 7 * 86_400).await;
                        return Some(label);
                    }
                }
            }
        }
    }

    // 2) BigDataCloud free reverse geocode fallback (no key)
    let bdc_url = format!(
        "https://api.bigdatacloud.net/data/reverse-geocode-client?latitude={lat:.5}&longitude={lng:.5}&localityLanguage=en"
    );
    if let Ok(res) = state
        .http
        .get(&bdc_url)
        .timeout(std::time::Duration::from_secs(6))
        .send()
        .await
    {
        if res.status().is_success() {
            if let Ok(v) = res.json::<Value>().await {
                let city = v
                    .get("city")
                    .and_then(|x| x.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| v.get("locality").and_then(|x| x.as_str()))
                    .unwrap_or("")
                    .trim();
                let region = v
                    .get("principalSubdivision")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .trim();
                let country = v
                    .get("countryName")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .trim();
                let mut parts: Vec<&str> = Vec::new();
                if !city.is_empty() {
                    parts.push(city);
                }
                if !region.is_empty() && !region.eq_ignore_ascii_case(city) {
                    parts.push(region);
                }
                if !country.is_empty() {
                    parts.push(country);
                }
                if !parts.is_empty() {
                    let label = parts.join(", ");
                    state.cache.set_json(&cache_key, &label, 7 * 86_400).await;
                    return Some(label);
                }
            }
        }
    }

    None
}

/// Haversine distance in meters between two WGS84 points.
fn distance_meters(lat1: f64, lng1: f64, lat2: f64, lng2: f64) -> f64 {
    let r = 6_371_000.0_f64;
    let dlat = (lat2 - lat1).to_radians();
    let dlng = (lng2 - lng1).to_radians();
    let a = (dlat / 2.0).sin().powi(2)
        + lat1.to_radians().cos() * lat2.to_radians().cos() * (dlng / 2.0).sin().powi(2);
    2.0 * r * a.sqrt().asin()
}

/// 100% free, zero-API-key IP geolocation with 24h Redis caching (ipwho.is -> freeipapi.com fallback).
pub async fn geolocate_ip(state: &SharedState, ip: &str) -> Option<GeoIpResult> {
    if !is_public_ip(ip) {
        return None;
    }
    let cache_key = format!("oe:geoip:{ip}");
    if let Some(cached) = state.cache.get_json::<GeoIpResult>(&cache_key).await {
        return Some(cached);
    }

    // 1) Primary free HTTPS provider: ipwho.is (no key required)
    if let Ok(res) = state
        .http
        .get(format!("https://ipwho.is/{ip}"))
        .timeout(std::time::Duration::from_secs(6))
        .send()
        .await
    {
        if res.status().is_success() {
            if let Ok(v) = res.json::<Value>().await {
                if v.get("success").and_then(|s| s.as_bool()) == Some(true) {
                    if let (Some(lat), Some(lng)) = (
                        v.get("latitude").and_then(|x| x.as_f64()),
                        v.get("longitude").and_then(|x| x.as_f64()),
                    ) {
                        let parts: Vec<&str> = [
                            v.get("city").and_then(|x| x.as_str()).unwrap_or(""),
                            v.get("region").and_then(|x| x.as_str()).unwrap_or(""),
                            v.get("country").and_then(|x| x.as_str()).unwrap_or(""),
                        ]
                        .into_iter()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .collect();
                        let isp = v
                            .get("connection")
                            .and_then(|c| c.get("isp").or_else(|| c.get("org")))
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        let out = GeoIpResult {
                            lat,
                            lng,
                            label: parts.join(", "),
                            isp,
                        };
                        state.cache.set_json(&cache_key, &out, 86_400).await;
                        return Some(out);
                    }
                }
            }
        }
    }

    // 2) Fallback free HTTPS provider: freeipapi.com (no key required)
    if let Ok(res) = state
        .http
        .get(format!("https://freeipapi.com/api/json/{ip}"))
        .timeout(std::time::Duration::from_secs(6))
        .send()
        .await
    {
        if res.status().is_success() {
            if let Ok(v) = res.json::<Value>().await {
                if let (Some(lat), Some(lng)) = (
                    v.get("latitude").and_then(|x| x.as_f64()),
                    v.get("longitude").and_then(|x| x.as_f64()),
                ) {
                    if lat != 0.0 || lng != 0.0 {
                        let parts: Vec<&str> = [
                            v.get("cityName").and_then(|x| x.as_str()).unwrap_or(""),
                            v.get("regionName").and_then(|x| x.as_str()).unwrap_or(""),
                            v.get("countryName").and_then(|x| x.as_str()).unwrap_or(""),
                        ]
                        .into_iter()
                        .map(str::trim)
                        .filter(|s| !s.is_empty() && *s != "-")
                        .collect();
                        let out = GeoIpResult {
                            lat,
                            lng,
                            label: parts.join(", "),
                            isp: String::new(),
                        };
                        state.cache.set_json(&cache_key, &out, 86_400).await;
                        return Some(out);
                    }
                }
            }
        }
    }

    None
}

#[allow(clippy::too_many_arguments)]
pub async fn record_agent_location(
    state: &SharedState,
    agent_id: &str,
    lat: f64,
    lng: f64,
    accuracy_m: Option<f64>,
    source: &str,
    label: &str,
    ip: &str,
    isp: &str,
    now: i64,
) -> Result<(), sqlx::Error> {
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lng) {
        return Ok(());
    }
    sqlx::query(
        "UPDATE agents
         SET last_lat = $1,
             last_lng = $2,
             location_accuracy_m = $3,
             location_source = $4,
             location_label = CASE
                 WHEN $5 <> '' THEN $5
                 WHEN location_source = $4 THEN location_label
                 ELSE ''
             END,
             location_isp = CASE
                 WHEN $6 <> '' THEN $6
                 WHEN location_source = $4 THEN location_isp
                 ELSE ''
             END,
             location_updated_at = $7
         WHERE id = $8",
    )
    .bind(lat)
    .bind(lng)
    .bind(accuracy_m)
    .bind(source)
    .bind(label)
    .bind(isp)
    .bind(now)
    .bind(agent_id)
    .execute(&state.db)
    .await?;

    // Only append a history point if moved > 150m or > 6 hours since last point
    let last: Option<(f64, f64, i64, String)> = sqlx::query_as(
        "SELECT lat, lng, ts, source FROM agent_locations WHERE agent_id = $1 ORDER BY ts DESC LIMIT 1",
    )
    .bind(agent_id)
    .fetch_optional(&state.db)
    .await?;

    let should_insert = match last {
        None => true,
        Some((plat, plng, pts, psrc)) => {
            distance_meters(plat, plng, lat, lng) > 150.0
                || (now - pts) > 6 * 3600 * 1000
                || psrc != source
        }
    };
    if should_insert {
        sqlx::query(
            "INSERT INTO agent_locations (agent_id, lat, lng, accuracy_m, source, label, ip, isp, ts)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)",
        )
        .bind(agent_id)
        .bind(lat)
        .bind(lng)
        .bind(accuracy_m)
        .bind(source)
        .bind(label)
        .bind(ip)
        .bind(isp)
        .bind(now)
        .execute(&state.db)
        .await?;
    }
    Ok(())
}

/// Handle device GPS/IP geolocation and Missing Device sighting alerts during agent ingest.
#[allow(clippy::too_many_arguments)]
pub async fn process_ingest_location(
    state: &SharedState,
    agent: &AgentRow,
    reported_loc: Option<&DeviceLocation>,
    client_ip: &str,
    connected_via: &str,
    from_proxy: bool,
    host_ip: Option<IpAddr>,
    now: i64,
) {
    // 1) Fetch current stored location & missing flag first so we enforce strict source priority
    let meta_row: Option<(
        Option<f64>,
        Option<f64>,
        String,
        String,
        String,
        Option<i64>,
        bool,
        Value,
    )> = sqlx::query_as(
        "SELECT last_lat, last_lng, location_source, location_label, location_isp, location_updated_at, is_missing, mac_addresses
         FROM agents WHERE id = $1",
    )
    .bind(&agent.id)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();

    let Some((mut lat, mut lng, mut loc_src, mut loc_label, loc_isp, mut loc_ts, is_missing, macs)) =
        meta_row
    else {
        return;
    };

    let is_high_precision = |src: &str| matches!(src, "gps" | "wifi" | "os_location");

    // 2) If agent reported a location fix (OS GPS/Wi-Fi or agent WAN IP fallback), record it respecting priority
    if let Some(loc) = reported_loc {
        let src = if loc.source.trim().is_empty() {
            "gps"
        } else {
            loc.source.trim()
        };
        // Never downgrade a fresh (<12h) OS GPS/Wi-Fi fix or manual pin with a lower-accuracy IP report
        let skip_downgrade = src == "ip"
            && (loc_src == "manual"
                || (is_high_precision(&loc_src)
                    && loc_ts.map(|ts| now - ts < 12 * 3_600_000).unwrap_or(false)));

        if !skip_downgrade {
            let label = loc.label.as_deref().unwrap_or("").trim();
            let _ = record_agent_location(
                state,
                &agent.id,
                loc.lat,
                loc.lng,
                loc.accuracy_m,
                src,
                label,
                client_ip,
                "",
                now,
            )
            .await;
            lat = Some(loc.lat);
            lng = Some(loc.lng);
            loc_src = src.to_string();
            if !label.is_empty() {
                loc_label = label.to_string();
            }
            loc_ts = Some(now);

            // Reverse-geocode GPS/Wi-Fi coordinates in background so the pin shows the real city/country
            if label.is_empty() && is_high_precision(src) {
                let st = state.clone();
                let ag_id = agent.id.clone();
                let rlat = loc.lat;
                let rlng = loc.lng;
                tokio::spawn(async move {
                    if let Some(resolved) = reverse_geocode(&st, rlat, rlng).await {
                        let _ = sqlx::query(
                            "UPDATE agents SET location_label = $1
                             WHERE id = $2 AND location_source IN ('gps','wifi','os_location')",
                        )
                        .bind(&resolved)
                        .bind(&ag_id)
                        .execute(&st.db)
                        .await;
                        let _ = sqlx::query(
                            "UPDATE agent_locations SET label = $1
                             WHERE id = (SELECT id FROM agent_locations WHERE agent_id = $2 ORDER BY ts DESC LIMIT 1)
                               AND label = ''",
                        )
                        .bind(&resolved)
                        .bind(&ag_id)
                        .execute(&st.db)
                        .await;
                        st.broadcast(json!({ "type": "map_updated", "agent_id": ag_id }));
                    }
                });
            }
        }
    }

    // 3) Free server-side IP geolocation fallback ONLY when:
    //    - client_ip is genuinely a public Internet IP (never LAN/private/non-RFC1918 local subnet like 172.10.10.x)
    //    - device is not manually pinned
    //    - we do NOT overwrite an existing GPS/Wi-Fi fix unless the device moved to a DIFFERENT public IP & GPS is stale (>2h)
    let last_recorded_ip: Option<String> = sqlx::query_scalar(
        "SELECT ip FROM agent_locations WHERE agent_id = $1 ORDER BY ts DESC LIMIT 1",
    )
    .bind(&agent.id)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();

    let ip_changed = last_recorded_ip
        .as_deref()
        .map(|prev| !prev.is_empty() && prev != client_ip)
        .unwrap_or(false);

    let protected_by_gps = is_high_precision(&loc_src)
        && (!ip_changed || loc_ts.map(|ts| now - ts < 2 * 3_600_000).unwrap_or(false));

    let needs_ip_geo = reported_loc.is_none()
        && loc_src != "manual"
        && !protected_by_gps
        && (lat.is_none() || ip_changed || loc_ts.map(|ts| now - ts > 1_800_000).unwrap_or(true))
        && is_geolocatable_public_ip(state, client_ip, from_proxy, host_ip, connected_via, Some(&macs)).await;

    if needs_ip_geo {
        let st = state.clone();
        let ag_id = agent.id.clone();
        let ip = client_ip.to_string();
        tokio::spawn(async move {
            if let Some(geo) = geolocate_ip(&st, &ip).await {
                let _ = record_agent_location(
                    &st,
                    &ag_id,
                    geo.lat,
                    geo.lng,
                    Some(5000.0),
                    "ip",
                    &geo.label,
                    &ip,
                    &geo.isp,
                    openendpoint_common::now_ms(),
                )
                .await;
                st.broadcast(json!({ "type": "map_updated", "agent_id": ag_id }));
            }
        });
    }

    // 4) If device is flagged as Missing / Lost, raise an emergency sighting alert!
    if is_missing {
        let coords = match (lat, lng) {
            (Some(la), Some(ln)) => format!("{la:.5}, {ln:.5}"),
            _ => "coordinates pending".to_string(),
        };
        let place = if !loc_label.is_empty() {
            format!("{loc_label} ({coords})")
        } else {
            coords
        };
        let isp_part = if !loc_isp.is_empty() {
            format!(" · ISP: {loc_isp}")
        } else {
            String::new()
        };
        let msg = format!(
            "Missing device \"{}\" ({}) just came online via {}!\nLast location: {}\nIP: {}{}",
            agent.name,
            agent.hostname,
            connected_via.to_uppercase(),
            place,
            client_ip,
            isp_part
        );
        let _ = crate::alerts::emit_missing_device_alert(state, agent, &msg).await;
    }
}

pub async fn list_map_devices(State(state): State<SharedState>) -> ApiResult<Value> {
    let rows = sqlx::query_as::<_, MapDeviceRow>(
        r#"
        SELECT a.id, a.name, a.hostname, a.os, a.arch, a.version, a.disabled, a.last_seen,
               a.last_ip, a.connected_via, a.organization, a.location, a.department, a.assigned_user,
               COALESCE(a.custom_fields->>'categories', '') AS category,
               a.last_lat, a.last_lng, a.location_accuracy_m, a.location_source,
               a.location_label, a.location_isp, a.location_updated_at,
               a.is_missing, a.missing_note, a.missing_marked_at,
               m.battery_pct
        FROM agents a
        LEFT JOIN LATERAL (
            SELECT battery_pct FROM metrics WHERE agent_id = a.id ORDER BY ts DESC LIMIT 1
        ) m ON TRUE
        WHERE a.trashed_at IS NULL AND a.disposed_at IS NULL
        ORDER BY a.is_missing DESC, LOWER(a.name) ASC
        "#,
    )
    .fetch_all(&state.db)
    .await?;

    let now = openendpoint_common::now_ms();
    let devices: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            let online = !r.disabled
                && r.last_seen
                    .map(|ts| now - ts < 120_000)
                    .unwrap_or(false);
            let mut v = serde_json::to_value(&r).unwrap_or_default();
            if let Some(obj) = v.as_object_mut() {
                obj.insert("online".into(), json!(online));
            }
            v
        })
        .collect();

    Ok(Json(json!({ "devices": devices })))
}

pub async fn device_location_history(
    State(state): State<SharedState>,
    Path(id): Path<String>,
) -> ApiResult<Value> {
    let points = sqlx::query_as::<_, LocationHistoryRow>(
        "SELECT id, lat, lng, accuracy_m, source, label, ip, isp, ts
         FROM agent_locations
         WHERE agent_id = $1
         ORDER BY ts DESC
         LIMIT 50",
    )
    .bind(&id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!({ "points": points })))
}

#[derive(Deserialize)]
pub struct MissingInput {
    pub is_missing: bool,
    #[serde(default)]
    pub note: String,
}

pub async fn set_device_missing(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
    Json(body): Json<MissingInput>,
) -> ApiResult<Value> {
    require_operator(&claims)?;
    let marked_at = if body.is_missing {
        Some(openendpoint_common::now_ms())
    } else {
        None
    };
    sqlx::query(
        "UPDATE agents SET is_missing = $1, missing_note = $2, missing_marked_at = $3 WHERE id = $4",
    )
    .bind(body.is_missing)
    .bind(body.note.trim())
    .bind(marked_at)
    .bind(&id)
    .execute(&state.db)
    .await?;

    audit(
        &state,
        &claims.username,
        if body.is_missing {
            "map.mark_missing"
        } else {
            "map.mark_found"
        },
        &id,
    )
    .await;
    state.broadcast(json!({ "type": "map_updated", "agent_id": id }));
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct ManualLocationInput {
    pub lat: Option<f64>,
    pub lng: Option<f64>,
    #[serde(default)]
    pub label: String,
}

pub async fn set_device_location(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
    Json(body): Json<ManualLocationInput>,
) -> ApiResult<Value> {
    require_operator(&claims)?;
    match (body.lat, body.lng) {
        (Some(lat), Some(lng)) => {
            if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lng) {
                return Err(AppError::bad("invalid latitude or longitude"));
            }
            let raw_label = body.label.trim();
            let resolved_label = if raw_label.is_empty() || raw_label.eq_ignore_ascii_case("manual pin") {
                reverse_geocode(&state, lat, lng)
                    .await
                    .unwrap_or_else(|| "Manual Pin".into())
            } else {
                raw_label.to_string()
            };
            record_agent_location(
                &state,
                &id,
                lat,
                lng,
                Some(25.0),
                "manual",
                &resolved_label,
                "",
                "",
                openendpoint_common::now_ms(),
            )
            .await?;
            audit(&state, &claims.username, "map.set_pin", &id).await;
        }
        _ => {
            sqlx::query(
                "UPDATE agents
                 SET last_lat = NULL, last_lng = NULL, location_accuracy_m = NULL,
                     location_source = '', location_label = '', location_updated_at = NULL
                 WHERE id = $1",
            )
            .bind(&id)
            .execute(&state.db)
            .await?;
            audit(&state, &claims.username, "map.clear_pin", &id).await;
        }
    }
    state.broadcast(json!({ "type": "map_updated", "agent_id": id }));
    Ok(Json(json!({ "ok": true })))
}

pub async fn locate_device_ip(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Value> {
    require_operator(&claims)?;
    let row: Option<(String, String, Value)> =
        sqlx::query_as("SELECT last_ip, connected_via, mac_addresses FROM agents WHERE id = $1")
            .bind(&id)
            .fetch_optional(&state.db)
            .await?;
    let Some((ip, connected_via, macs)) = row else {
        return Err(AppError::NotFound("device not found".into()));
    };
    let host_ip = headers
        .get("host")
        .and_then(|v| v.to_str().ok())
        .and_then(parse_url_ip);
    let from_proxy = headers.contains_key("x-forwarded-for")
        || headers.contains_key("x-real-ip")
        || headers.contains_key("cf-connecting-ip");
    if !is_geolocatable_public_ip(&state, &ip, from_proxy, host_ip, &connected_via, Some(&macs))
        .await
    {
        return Err(AppError::bad(format!(
            "Device IP ({}) is a local LAN IP (not a public Internet IP). Use OS GPS/Wi-Fi location, Set Pin, or connect the agent via your public HTTPS domain.",
            if ip.is_empty() { "unknown" } else { &ip }
        )));
    }
    let Some(geo) = geolocate_ip(&state, &ip).await else {
        return Err(AppError::bad(
            "Free IP geolocation lookup returned no result for this IP right now.",
        ));
    };
    record_agent_location(
        &state,
        &id,
        geo.lat,
        geo.lng,
        Some(5000.0),
        "ip",
        &geo.label,
        &ip,
        &geo.isp,
        openendpoint_common::now_ms(),
    )
    .await?;
    state.broadcast(json!({ "type": "map_updated", "agent_id": id }));
    Ok(Json(json!({
        "ok": true,
        "lat": geo.lat,
        "lng": geo.lng,
        "label": geo.label,
        "isp": geo.isp,
    })))
}
