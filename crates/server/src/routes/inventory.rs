use crate::auth::{require_operator, Claims};
use crate::error::{ApiResult, AppError};
use crate::routes::agents::audit;
use crate::state::SharedState;
use axum::extract::{Path, State};
use axum::response::IntoResponse;
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::FromRow;

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct InventoryAutoRuleRow {
    pub id: String,
    pub name: String,
    pub match_field: String,
    pub match_value: String,
    pub organization: String,
    pub location: String,
    pub department: String,
    pub enabled: bool,
    pub created_at: i64,
}

fn rule_matches_agent(
    rule: &InventoryAutoRuleRow,
    hostname: &str,
    name: &str,
    os: &str,
    tags: &Value,
    macs: &Value,
) -> bool {
    let needle = rule.match_value.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return false;
    }
    match rule.match_field.as_str() {
        "os" => os.to_ascii_lowercase().contains(&needle),
        "tag" => tags.to_string().to_ascii_lowercase().contains(&needle),
        "mac" => macs.to_string().to_ascii_lowercase().contains(&needle),
        _ => {
            hostname.to_ascii_lowercase().contains(&needle)
                || name.to_ascii_lowercase().contains(&needle)
        }
    }
}

/// Apply active auto-assignment rules to a single agent (only fills blank fields unless `overwrite` is true).
pub async fn apply_rules_for_agent(
    state: &SharedState,
    agent_id: &str,
    overwrite: bool,
) -> Result<bool, sqlx::Error> {
    let rules = sqlx::query_as::<_, InventoryAutoRuleRow>(
        "SELECT * FROM inventory_auto_rules WHERE enabled = TRUE ORDER BY created_at ASC",
    )
    .fetch_all(&state.db)
    .await?;
    if rules.is_empty() {
        return Ok(false);
    }

    let row = sqlx::query(
        "SELECT name, hostname, os, tags, mac_addresses, organization, location, department
         FROM agents WHERE id = $1",
    )
    .bind(agent_id)
    .fetch_optional(&state.db)
    .await?;
    let Some(r) = row else {
        return Ok(false);
    };
    use sqlx::Row;
    let name: String = r.get("name");
    let hostname: String = r.get("hostname");
    let os: String = r.get("os");
    let tags: Value = r.get("tags");
    let macs: Value = r.get("mac_addresses");
    let mut org: String = r.get("organization");
    let mut loc: String = r.get("location");
    let mut dept: String = r.get("department");

    let mut changed = false;
    for rule in &rules {
        if !rule_matches_agent(rule, &hostname, &name, &os, &tags, &macs) {
            continue;
        }
        if !rule.organization.is_empty() && (overwrite || org.is_empty()) && org != rule.organization
        {
            org = rule.organization.clone();
            changed = true;
        }
        if !rule.location.is_empty() && (overwrite || loc.is_empty()) && loc != rule.location {
            loc = rule.location.clone();
            changed = true;
        }
        if !rule.department.is_empty() && (overwrite || dept.is_empty()) && dept != rule.department {
            dept = rule.department.clone();
            changed = true;
        }
    }

    if changed {
        sqlx::query(
            "UPDATE agents SET organization = $1, location = $2, department = $3 WHERE id = $4",
        )
        .bind(&org)
        .bind(&loc)
        .bind(&dept)
        .bind(agent_id)
        .execute(&state.db)
        .await?;
    }
    Ok(changed)
}

pub async fn list_rules(State(state): State<SharedState>) -> ApiResult<Value> {
    let rules = sqlx::query_as::<_, InventoryAutoRuleRow>(
        "SELECT * FROM inventory_auto_rules ORDER BY created_at DESC",
    )
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!({ "rules": rules })))
}

#[derive(Deserialize)]
pub struct AutoRuleInput {
    pub name: String,
    #[serde(default = "default_match_field")]
    pub match_field: String,
    pub match_value: String,
    #[serde(default)]
    pub organization: String,
    #[serde(default)]
    pub location: String,
    #[serde(default)]
    pub department: String,
}

fn default_match_field() -> String {
    "hostname".into()
}

pub async fn create_rule(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<AutoRuleInput>,
) -> Result<impl IntoResponse, AppError> {
    require_operator(&claims)?;
    let name = body.name.trim();
    let match_value = body.match_value.trim();
    if name.is_empty() || match_value.is_empty() {
        return Err(AppError::bad("rule name and match value are required"));
    }
    let org = body.organization.trim();
    let loc = body.location.trim();
    let dept = body.department.trim();
    if org.is_empty() && loc.is_empty() && dept.is_empty() {
        return Err(AppError::bad(
            "provide at least one of organization, location, or department",
        ));
    }
    let match_field = match body.match_field.trim().to_ascii_lowercase().as_str() {
        "mac" => "mac",
        "os" => "os",
        "tag" => "tag",
        _ => "hostname",
    };

    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO inventory_auto_rules
         (id, name, match_field, match_value, organization, location, department, enabled, created_at)
         VALUES ($1,$2,$3,$4,$5,$6,$7,TRUE,$8)",
    )
    .bind(&id)
    .bind(name)
    .bind(match_field)
    .bind(match_value)
    .bind(org)
    .bind(loc)
    .bind(dept)
    .bind(openendpoint_common::now_ms())
    .execute(&state.db)
    .await?;

    audit(&state, &claims.username, "inventory_rule.create", name).await;
    Ok((axum::http::StatusCode::CREATED, Json(json!({ "id": id }))))
}

#[derive(Deserialize)]
pub struct AutoRulePatch {
    pub enabled: Option<bool>,
}

pub async fn update_rule(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
    Json(body): Json<AutoRulePatch>,
) -> ApiResult<Value> {
    require_operator(&claims)?;
    if let Some(enabled) = body.enabled {
        sqlx::query("UPDATE inventory_auto_rules SET enabled = $1 WHERE id = $2")
            .bind(enabled)
            .bind(&id)
            .execute(&state.db)
            .await?;
    }
    audit(&state, &claims.username, "inventory_rule.update", &id).await;
    Ok(Json(json!({ "ok": true })))
}

pub async fn delete_rule(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, AppError> {
    require_operator(&claims)?;
    sqlx::query("DELETE FROM inventory_auto_rules WHERE id = $1")
        .bind(&id)
        .execute(&state.db)
        .await?;
    audit(&state, &claims.username, "inventory_rule.delete", &id).await;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct ApplyRulesInput {
    #[serde(default)]
    pub overwrite: bool,
}

pub async fn apply_rules(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<ApplyRulesInput>,
) -> ApiResult<Value> {
    require_operator(&claims)?;
    let ids: Vec<(String,)> = sqlx::query_as("SELECT id FROM agents")
        .fetch_all(&state.db)
        .await?;
    let mut updated = 0usize;
    for (id,) in ids {
        if apply_rules_for_agent(&state, &id, body.overwrite).await? {
            updated += 1;
        }
    }
    if updated > 0 {
        state.broadcast(json!({ "type": "agent_updated" }));
    }
    audit(
        &state,
        &claims.username,
        "inventory_rule.apply",
        &format!("updated {updated} computers"),
    )
    .await;
    Ok(Json(json!({ "ok": true, "updated": updated })))
}

#[derive(Deserialize)]
pub struct BulkAssignInput {
    pub agent_ids: Vec<String>,
    pub organization: Option<String>,
    pub location: Option<String>,
    pub department: Option<String>,
}

pub async fn bulk_assign(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<BulkAssignInput>,
) -> ApiResult<Value> {
    require_operator(&claims)?;
    if body.agent_ids.is_empty() {
        return Err(AppError::bad("select at least one computer"));
    }
    for id in &body.agent_ids {
        if let Some(ref org) = body.organization {
            sqlx::query("UPDATE agents SET organization = $1 WHERE id = $2")
                .bind(org.trim())
                .bind(id)
                .execute(&state.db)
                .await?;
        }
        if let Some(ref loc) = body.location {
            sqlx::query("UPDATE agents SET location = $1 WHERE id = $2")
                .bind(loc.trim())
                .bind(id)
                .execute(&state.db)
                .await?;
        }
        if let Some(ref dept) = body.department {
            sqlx::query("UPDATE agents SET department = $1 WHERE id = $2")
                .bind(dept.trim())
                .bind(id)
                .execute(&state.db)
                .await?;
        }
    }
    state.broadcast(json!({ "type": "agent_updated" }));
    audit(
        &state,
        &claims.username,
        "inventory.bulk_assign",
        &format!("{} computers", body.agent_ids.len()),
    )
    .await;
    Ok(Json(json!({ "ok": true, "updated": body.agent_ids.len() })))
}
