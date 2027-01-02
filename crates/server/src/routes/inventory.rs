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

// ---------------------------------------------------------------------------
// Google-Sheets-Style Dynamic Inventory Columns & Inline Cell Persistence
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct InventoryColumnRow {
    pub id: String,
    pub col_key: String,
    pub label: String,
    pub data_source: String,
    pub col_type: String,
    pub width_px: i32,
    pub position: i32,
    pub visible: bool,
    pub created_at: i64,
}

struct DefaultCol<'a> {
    col_key: &'a str,
    label: &'a str,
    data_source: &'a str,
    col_type: &'a str,
    width_px: i32,
}

const DEFAULT_COLUMNS: &[DefaultCol<'static>] = &[
    DefaultCol { col_key: "row_no", label: "No", data_source: "auto_no", col_type: "readonly", width_px: 56 },
    DefaultCol { col_key: "model", label: "Model", data_source: "agent.computer_model", col_type: "text", width_px: 175 },
    DefaultCol { col_key: "floor", label: "Floor", data_source: "manual", col_type: "text", width_px: 90 },
    DefaultCol { col_key: "campus", label: "Campus", data_source: "manual", col_type: "text", width_px: 125 },
    DefaultCol { col_key: "location", label: "Location", data_source: "agent.location", col_type: "text", width_px: 145 },
    DefaultCol { col_key: "hostname", label: "Hostname", data_source: "agent.hostname", col_type: "text", width_px: 175 },
    DefaultCol { col_key: "mac_address", label: "MAC Address", data_source: "agent.mac_address", col_type: "text", width_px: 165 },
    DefaultCol { col_key: "monitor", label: "Monitor", data_source: "agent.monitor", col_type: "text", width_px: 195 },
    DefaultCol { col_key: "ram", label: "RAM", data_source: "agent.ram", col_type: "text", width_px: 110 },
    DefaultCol { col_key: "cpu", label: "CPU", data_source: "agent.cpu", col_type: "text", width_px: 215 },
    DefaultCol { col_key: "storage", label: "HDD/SSD/M.2", data_source: "agent.storage", col_type: "text", width_px: 190 },
    DefaultCol { col_key: "purchase_date", label: "Purchase Date", data_source: "manual", col_type: "date", width_px: 135 },
    DefaultCol { col_key: "price", label: "Price", data_source: "manual", col_type: "currency", width_px: 110 },
    DefaultCol { col_key: "status", label: "Status", data_source: "agent.status", col_type: "text", width_px: 115 },
    DefaultCol { col_key: "note", label: "Note", data_source: "agent.note", col_type: "text", width_px: 220 },
    DefaultCol { col_key: "categories", label: "Categories", data_source: "manual", col_type: "text", width_px: 145 },
];

pub async fn seed_default_columns(state: &SharedState) -> Result<(), sqlx::Error> {
    let existing: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM inventory_columns")
        .fetch_one(&state.db)
        .await?;
    if existing.0 > 0 {
        return Ok(());
    }
    let now = openendpoint_common::now_ms();
    for (idx, col) in DEFAULT_COLUMNS.iter().enumerate() {
        sqlx::query(
            "INSERT INTO inventory_columns (id, col_key, label, data_source, col_type, width_px, position, visible, created_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,TRUE,$8)",
        )
        .bind(format!("col_{}", col.col_key))
        .bind(col.col_key)
        .bind(col.label)
        .bind(col.data_source)
        .bind(col.col_type)
        .bind(col.width_px)
        .bind(idx as i32)
        .bind(now)
        .execute(&state.db)
        .await?;
    }
    tracing::info!("seeded default Tool 3 inventory sheet columns");
    Ok(())
}

pub async fn list_columns(State(state): State<SharedState>) -> ApiResult<Value> {
    let columns = sqlx::query_as::<_, InventoryColumnRow>(
        "SELECT * FROM inventory_columns ORDER BY position ASC, created_at ASC",
    )
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!({ "columns": columns })))
}

#[derive(Deserialize)]
pub struct InsertColumnInput {
    pub label: String,
    #[serde(default = "default_source")]
    pub data_source: String,
    #[serde(default = "default_col_type")]
    pub col_type: String,
    pub position: Option<i32>,
    pub width_px: Option<i32>,
}
fn default_source() -> String {
    "manual".into()
}
fn default_col_type() -> String {
    "text".into()
}

fn sanitize_source(raw: &str) -> String {
    let s = raw.trim().to_ascii_lowercase();
    match s.as_str() {
        "manual"
        | "auto_no"
        | "agent.computer_model"
        | "agent.hostname"
        | "agent.mac_address"
        | "agent.monitor"
        | "agent.ram"
        | "agent.cpu"
        | "agent.gpu"
        | "agent.storage"
        | "agent.status"
        | "agent.os"
        | "agent.version"
        | "agent.hardware_id"
        | "agent.serial_number"
        | "agent.location"
        | "agent.organization"
        | "agent.department"
        | "agent.assigned_user"
        | "agent.asset_tag"
        | "agent.note" => s,
        _ => "manual".into(),
    }
}

fn sanitize_col_type(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "number" => "number".into(),
        "currency" => "currency".into(),
        "date" => "date".into(),
        "readonly" => "readonly".into(),
        _ => "text".into(),
    }
}

fn slugify_key(label: &str) -> String {
    let slug: String = label
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let trimmed = slug.trim_matches('_');
    let base = if trimmed.is_empty() { "col" } else { trimmed };
    let suffix = &uuid::Uuid::new_v4().simple().to_string()[..6];
    format!("custom_{base}_{suffix}")
}

pub async fn insert_column(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<InsertColumnInput>,
) -> Result<impl IntoResponse, AppError> {
    require_operator(&claims)?;
    let label = body.label.trim();
    if label.is_empty() || label.len() > 80 {
        return Err(AppError::bad("column name must be 1-80 characters"));
    }
    let data_source = sanitize_source(&body.data_source);
    let col_type = sanitize_col_type(&body.col_type);
    let width_px = body.width_px.unwrap_or(145).clamp(56, 520);

    let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM inventory_columns")
        .fetch_one(&state.db)
        .await?;
    let pos = body.position.unwrap_or(count.0 as i32).clamp(0, count.0 as i32);

    let id = uuid::Uuid::new_v4().to_string();
    let col_key = slugify_key(label);
    let now = openendpoint_common::now_ms();

    let mut tx = state.db.begin().await?;
    sqlx::query("UPDATE inventory_columns SET position = position + 1 WHERE position >= $1")
        .bind(pos)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO inventory_columns (id, col_key, label, data_source, col_type, width_px, position, visible, created_at)
         VALUES ($1,$2,$3,$4,$5,$6,$7,TRUE,$8)",
    )
    .bind(&id)
    .bind(&col_key)
    .bind(label)
    .bind(&data_source)
    .bind(&col_type)
    .bind(width_px)
    .bind(pos)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    audit(&state, &claims.username, "inventory.column.insert", label).await;
    state.broadcast(json!({ "type": "inventory_columns_changed" }));
    Ok((
        axum::http::StatusCode::CREATED,
        Json(json!({ "id": id, "col_key": col_key, "position": pos })),
    ))
}

#[derive(Deserialize)]
pub struct UpdateColumnInput {
    pub label: Option<String>,
    pub data_source: Option<String>,
    pub col_type: Option<String>,
    pub width_px: Option<i32>,
    pub position: Option<i32>,
    pub visible: Option<bool>,
}

pub async fn update_column(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
    Json(body): Json<UpdateColumnInput>,
) -> ApiResult<Value> {
    require_operator(&claims)?;
    let existing = sqlx::query_as::<_, InventoryColumnRow>(
        "SELECT * FROM inventory_columns WHERE id = $1",
    )
    .bind(&id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound("column not found".into()))?;

    let label = body
        .label
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s.len() <= 80)
        .unwrap_or(existing.label);
    let data_source = body
        .data_source
        .map(|s| sanitize_source(&s))
        .unwrap_or(existing.data_source);
    let col_type = body
        .col_type
        .map(|s| sanitize_col_type(&s))
        .unwrap_or(existing.col_type);
    let width_px = body.width_px.unwrap_or(existing.width_px).clamp(56, 520);
    let visible = body.visible.unwrap_or(existing.visible);

    let mut tx = state.db.begin().await?;
    let mut final_pos = existing.position;
    if let Some(target_pos) = body.position {
        let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM inventory_columns")
            .fetch_one(&mut *tx)
            .await?;
        let max_pos = (count.0 as i32 - 1).max(0);
        let new_pos = target_pos.clamp(0, max_pos);
        if new_pos != existing.position {
            if new_pos < existing.position {
                sqlx::query(
                    "UPDATE inventory_columns SET position = position + 1
                     WHERE position >= $1 AND position < $2",
                )
                .bind(new_pos)
                .bind(existing.position)
                .execute(&mut *tx)
                .await?;
            } else {
                sqlx::query(
                    "UPDATE inventory_columns SET position = position - 1
                     WHERE position > $1 AND position <= $2",
                )
                .bind(existing.position)
                .bind(new_pos)
                .execute(&mut *tx)
                .await?;
            }
            final_pos = new_pos;
        }
    }

    sqlx::query(
        "UPDATE inventory_columns
         SET label = $1, data_source = $2, col_type = $3, width_px = $4, position = $5, visible = $6
         WHERE id = $7",
    )
    .bind(&label)
    .bind(&data_source)
    .bind(&col_type)
    .bind(width_px)
    .bind(final_pos)
    .bind(visible)
    .bind(&id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    state.broadcast(json!({ "type": "inventory_columns_changed" }));
    Ok(Json(json!({ "ok": true })))
}

pub async fn delete_column(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, AppError> {
    require_operator(&claims)?;
    let mut tx = state.db.begin().await?;
    let existing: Option<(i32, String)> =
        sqlx::query_as("SELECT position, label FROM inventory_columns WHERE id = $1")
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((pos, label)) = existing else {
        return Err(AppError::NotFound("column not found".into()));
    };
    sqlx::query("DELETE FROM inventory_columns WHERE id = $1")
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE inventory_columns SET position = position - 1 WHERE position > $1")
        .bind(pos)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    audit(&state, &claims.username, "inventory.column.delete", &label).await;
    state.broadcast(json!({ "type": "inventory_columns_changed" }));
    Ok(Json(json!({ "ok": true })))
}

pub async fn reset_columns(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<Value> {
    require_operator(&claims)?;
    sqlx::query("DELETE FROM inventory_columns")
        .execute(&state.db)
        .await?;
    seed_default_columns(&state).await?;
    audit(&state, &claims.username, "inventory.column.reset", "defaults").await;
    state.broadcast(json!({ "type": "inventory_columns_changed" }));
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct ReorderColumnsInput {
    pub column_ids: Vec<String>,
}

pub async fn reorder_columns(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<ReorderColumnsInput>,
) -> ApiResult<Value> {
    require_operator(&claims)?;
    if body.column_ids.is_empty() {
        return Err(AppError::bad("column_ids cannot be empty"));
    }
    let mut tx = state.db.begin().await?;
    for (idx, id) in body.column_ids.iter().enumerate() {
        sqlx::query("UPDATE inventory_columns SET position = $1 WHERE id = $2")
            .bind(idx as i32)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    // Normalize any columns not listed (defensive) so positions remain gap-free
    let remaining: Vec<(String,)> = sqlx::query_as(
        "SELECT id FROM inventory_columns WHERE NOT (id = ANY($1)) ORDER BY position ASC, created_at ASC",
    )
    .bind(&body.column_ids)
    .fetch_all(&mut *tx)
    .await?;
    for (offset, (id,)) in remaining.into_iter().enumerate() {
        sqlx::query("UPDATE inventory_columns SET position = $1 WHERE id = $2")
            .bind((body.column_ids.len() + offset) as i32)
            .bind(&id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;

    state.broadcast(json!({ "type": "inventory_columns_changed" }));
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct CellUpdateInput {
    pub agent_id: String,
    pub col_key: String,
    pub data_source: Option<String>,
    pub value: String,
}

pub async fn update_cell(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<CellUpdateInput>,
) -> ApiResult<Value> {
    require_operator(&claims)?;
    let val = body.value.trim();
    if val.len() > 2000 {
        return Err(AppError::bad("cell value too long"));
    }
    let key = body.col_key.trim();
    if key.is_empty() || key.len() > 80 {
        return Err(AppError::bad("invalid column key"));
    }

    // Keep native agent columns synchronized when editing mapped fields
    let source = body.data_source.as_deref().unwrap_or("manual");
    match source {
        "agent.location" => {
            sqlx::query("UPDATE agents SET location = $1 WHERE id = $2")
                .bind(val)
                .bind(&body.agent_id)
                .execute(&state.db)
                .await?;
        }
        "agent.note" => {
            sqlx::query("UPDATE agents SET notes = $1 WHERE id = $2")
                .bind(val)
                .bind(&body.agent_id)
                .execute(&state.db)
                .await?;
        }
        "agent.organization" => {
            sqlx::query("UPDATE agents SET organization = $1 WHERE id = $2")
                .bind(val)
                .bind(&body.agent_id)
                .execute(&state.db)
                .await?;
        }
        "agent.department" => {
            sqlx::query("UPDATE agents SET department = $1 WHERE id = $2")
                .bind(val)
                .bind(&body.agent_id)
                .execute(&state.db)
                .await?;
        }
        "agent.assigned_user" => {
            sqlx::query("UPDATE agents SET assigned_user = $1 WHERE id = $2")
                .bind(val)
                .bind(&body.agent_id)
                .execute(&state.db)
                .await?;
        }
        "agent.asset_tag" => {
            sqlx::query("UPDATE agents SET asset_tag = $1 WHERE id = $2")
                .bind(val)
                .bind(&body.agent_id)
                .execute(&state.db)
                .await?;
        }
        _ => {
            sqlx::query(
                "UPDATE agents
                 SET custom_fields = jsonb_set(COALESCE(custom_fields, '{}'::jsonb), ARRAY[$1::text], to_jsonb($2::text), TRUE)
                 WHERE id = $3",
            )
            .bind(key)
            .bind(val)
            .bind(&body.agent_id)
            .execute(&state.db)
            .await?;
        }
    }

    state.broadcast(json!({
        "type": "agent_updated",
        "agent_id": body.agent_id,
    }));
    Ok(Json(json!({ "ok": true })))
}

// ---------------------------------------------------------------------------
// Tool 3 · IT Asset Disposal Register (Donate / Sell to Junk Collector / Throw Away)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct DisposalRow {
    pub id: String,
    pub source_agent_id: Option<String>,
    pub hostname: String,
    pub computer_model: String,
    pub serial_number: String,
    pub mac_address: String,
    pub cpu_model: String,
    pub gpu_model: String,
    pub ram_detail: String,
    pub storage_summary: String,
    pub monitor_summary: String,
    pub category: String,
    pub campus: String,
    pub floor: String,
    pub location: String,
    pub purchase_date: String,
    pub purchase_price_usd: Option<f64>,
    pub disposal_method: String,
    pub disposal_status: String,
    pub disposal_value_usd: Option<f64>,
    pub recipient: String,
    pub reason: String,
    pub notes: String,
    pub disposed_by: String,
    pub disposed_at: i64,
    pub approved_by: String,
    pub approved_at: Option<i64>,
}

fn normalize_disposal_method(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "donate" | "donated" | "donation" => "donate",
        "junk_sale" | "junk" | "sell" | "sold" | "scrap" | "junk_collector" => "junk_sale",
        _ => "trash",
    }
}

fn normalize_disposal_status(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "pending" | "awaiting_approval" | "waiting" => "pending",
        _ => "disposed",
    }
}

pub async fn list_disposals(State(state): State<SharedState>) -> ApiResult<Value> {
    let rows = sqlx::query_as::<_, DisposalRow>(
        "SELECT * FROM inventory_disposals
         ORDER BY CASE WHEN disposal_status = 'pending' THEN 0 ELSE 1 END, disposed_at DESC",
    )
    .fetch_all(&state.db)
    .await?;

    let mut pending = 0usize;
    let mut disposed = 0usize;
    let mut donate = 0usize;
    let mut junk_sale = 0usize;
    let mut trash = 0usize;
    let mut purchase_total_usd = 0.0_f64;
    let mut recovered_total_usd = 0.0_f64;
    for r in &rows {
        if r.disposal_status == "pending" {
            pending += 1;
        } else {
            disposed += 1;
        }
        match r.disposal_method.as_str() {
            "donate" => donate += 1,
            "junk_sale" => junk_sale += 1,
            _ => trash += 1,
        }
        if let Some(p) = r.purchase_price_usd {
            if p.is_finite() && p > 0.0 {
                purchase_total_usd += p;
            }
        }
        if let Some(v) = r.disposal_value_usd {
            if v.is_finite() && v > 0.0 {
                recovered_total_usd += v;
            }
        }
    }

    Ok(Json(json!({
        "disposals": rows,
        "summary": {
            "total": rows.len(),
            "pending": pending,
            "disposed": disposed,
            "donate": donate,
            "junk_sale": junk_sale,
            "trash": trash,
            "purchase_total_usd": (purchase_total_usd * 100.0).round() / 100.0,
            "recovered_total_usd": (recovered_total_usd * 100.0).round() / 100.0,
        }
    })))
}

#[derive(Deserialize)]
pub struct DisposeAgentInput {
    #[serde(default = "default_disposal_method")]
    pub disposal_method: String,
    #[serde(default = "default_disposal_status")]
    pub disposal_status: String,
    #[serde(default)]
    pub disposal_value_usd: Option<f64>,
    #[serde(default)]
    pub recipient: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub move_to_trash: bool,
}

fn default_disposal_method() -> String {
    "trash".into()
}
fn default_disposal_status() -> String {
    "pending".into()
}

fn summarize_json_hardware(val: &Value, kind: &str) -> String {
    let Some(arr) = val.as_array() else {
        return String::new();
    };
    let mut parts = Vec::new();
    for item in arr {
        match kind {
            "mac" => {
                if let Some(s) = item.as_str() {
                    if !s.trim().is_empty() {
                        parts.push(s.trim().to_string());
                    }
                } else if let Some(m) = item.get("mac").and_then(|x| x.as_str()) {
                    if !m.trim().is_empty() {
                        parts.push(m.trim().to_string());
                    }
                }
            }
            "storage" => {
                let model = item.get("model").and_then(|x| x.as_str()).unwrap_or("").trim();
                let dk = item.get("kind").and_then(|x| x.as_str()).unwrap_or("").trim();
                let sz = item.get("size_bytes").and_then(|x| x.as_u64()).unwrap_or(0);
                let gb = if sz > 0 {
                    format!("{:.0} GB", sz as f64 / (1024.0 * 1024.0 * 1024.0))
                } else {
                    String::new()
                };
                let label = [dk, model, gb.as_str()]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
                if !label.is_empty() {
                    parts.push(label);
                }
            }
            "monitor" => {
                let name = item.get("name").and_then(|x| x.as_str()).unwrap_or("").trim();
                let port = item.get("port").and_then(|x| x.as_str()).unwrap_or("").trim();
                if !name.is_empty() {
                    parts.push(if port.is_empty() {
                        name.to_string()
                    } else {
                        format!("{name} ({port})")
                    });
                }
            }
            _ => {}
        }
    }
    parts.join(", ")
}

pub async fn dispose_agent(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(agent_id): Path<String>,
    Json(body): Json<DisposeAgentInput>,
) -> Result<impl IntoResponse, AppError> {
    require_operator(&claims)?;
    let row = sqlx::query(
        "SELECT id, name, hostname, computer_model, serial_number, mac_addresses,
                cpu_model, gpu_model, ram_detail, storage_drives, monitors,
                location, notes, custom_fields
         FROM agents WHERE id = $1",
    )
    .bind(&agent_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound("device not found".into()))?;

    use sqlx::Row;
    let hostname: String = row.get::<String, _>("hostname");
    let name: String = row.get::<String, _>("name");
    let cf: Value = row.get("custom_fields");
    let cf_str = |k: &str| -> String {
        cf.get(k)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let model_override = cf_str("model");
    let computer_model = if !model_override.is_empty() {
        model_override
    } else {
        row.get::<String, _>("computer_model")
    };
    let serial_number: String = row.get("serial_number");
    let mac_address = summarize_json_hardware(&row.get::<Value, _>("mac_addresses"), "mac");
    let cpu_model: String = row.get("cpu_model");
    let gpu_model: String = row.get("gpu_model");
    let ram_detail: String = row.get("ram_detail");
    let storage_summary = summarize_json_hardware(&row.get::<Value, _>("storage_drives"), "storage");
    let monitor_summary = summarize_json_hardware(&row.get::<Value, _>("monitors"), "monitor");
    let location: String = row.get("location");
    let category = cf_str("categories");
    let campus = cf_str("campus");
    let floor = cf_str("floor");
    let purchase_date = cf_str("purchase_date");
    let purchase_price_usd = cf_str("price")
        .replace(['$', ',', ' '], "")
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0);

    let method = normalize_disposal_method(&body.disposal_method);
    let status = normalize_disposal_status(&body.disposal_status);
    let val_usd = body
        .disposal_value_usd
        .filter(|v| v.is_finite() && *v >= 0.0);
    let id = uuid::Uuid::new_v4().to_string();
    let now = openendpoint_common::now_ms();
    let eff_hostname = if hostname.trim().is_empty() { name } else { hostname };
    let (approved_by, approved_at): (&str, Option<i64>) = if status == "disposed" {
        (claims.username.as_str(), Some(now))
    } else {
        ("", None)
    };

    sqlx::query(
        "INSERT INTO inventory_disposals
         (id, source_agent_id, hostname, computer_model, serial_number, mac_address,
          cpu_model, gpu_model, ram_detail, storage_summary, monitor_summary,
          category, campus, floor, location, purchase_date, purchase_price_usd,
          disposal_method, disposal_status, disposal_value_usd, recipient, reason, notes,
          disposed_by, disposed_at, approved_by, approved_at)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22,$23,$24,$25,$26,$27)",
    )
    .bind(&id)
    .bind(&agent_id)
    .bind(&eff_hostname)
    .bind(&computer_model)
    .bind(&serial_number)
    .bind(&mac_address)
    .bind(&cpu_model)
    .bind(&gpu_model)
    .bind(&ram_detail)
    .bind(&storage_summary)
    .bind(&monitor_summary)
    .bind(&category)
    .bind(&campus)
    .bind(&floor)
    .bind(&location)
    .bind(&purchase_date)
    .bind(purchase_price_usd)
    .bind(method)
    .bind(status)
    .bind(val_usd)
    .bind(body.recipient.trim())
    .bind(body.reason.trim())
    .bind(body.notes.trim())
    .bind(&claims.username)
    .bind(now)
    .bind(approved_by)
    .bind(approved_at)
    .execute(&state.db)
    .await?;

    // Always remove the device completely from Active Inventory as soon as it enters Disposal
    // (whether Pending approval or Disposed), without putting it in the Trash auto-destruct queue.
    sqlx::query(
        "UPDATE agents SET disposed_at = $1, trashed_at = NULL, disabled = TRUE WHERE id = $2",
    )
    .bind(now)
    .bind(&agent_id)
    .execute(&state.db)
    .await?;

    // Invalidate cached auth record so the agent sees the disposed state immediately
    if let Ok(Some((key_hash,))) =
        sqlx::query_as::<_, (String,)>("SELECT agent_key_hash FROM agents WHERE id = $1")
            .bind(&agent_id)
            .fetch_optional(&state.db)
            .await
    {
        state.cache.del(&format!("oe:agent_auth:{key_hash}")).await;
    }

    audit(
        &state,
        &claims.username,
        "inventory.dispose",
        &format!("{eff_hostname} ({method}, {status})"),
    )
    .await;
    state.broadcast(json!({ "type": "agent_deleted", "agent_id": agent_id }));
    state.broadcast(json!({ "type": "inventory_changed" }));
    Ok(Json(json!({ "ok": true, "id": id, "disposal_method": method, "disposal_status": status })))
}

#[derive(Deserialize)]
pub struct ManualDisposalInput {
    pub hostname: String,
    #[serde(default)]
    pub computer_model: String,
    #[serde(default)]
    pub serial_number: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub campus: String,
    #[serde(default)]
    pub floor: String,
    #[serde(default)]
    pub location: String,
    #[serde(default)]
    pub purchase_date: String,
    #[serde(default)]
    pub purchase_price_usd: Option<f64>,
    #[serde(default = "default_disposal_method")]
    pub disposal_method: String,
    #[serde(default = "default_disposal_status")]
    pub disposal_status: String,
    #[serde(default)]
    pub disposal_value_usd: Option<f64>,
    #[serde(default)]
    pub recipient: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub notes: String,
}

pub async fn create_manual_disposal(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<ManualDisposalInput>,
) -> Result<impl IntoResponse, AppError> {
    require_operator(&claims)?;
    let hostname = body.hostname.trim();
    let model = body.computer_model.trim();
    if hostname.is_empty() && model.is_empty() {
        return Err(AppError::bad("provide a device hostname or model"));
    }
    let method = normalize_disposal_method(&body.disposal_method);
    let status = normalize_disposal_status(&body.disposal_status);
    let id = uuid::Uuid::new_v4().to_string();
    let now = openendpoint_common::now_ms();
    let (approved_by, approved_at): (&str, Option<i64>) = if status == "disposed" {
        (claims.username.as_str(), Some(now))
    } else {
        ("", None)
    };
    sqlx::query(
        "INSERT INTO inventory_disposals
         (id, source_agent_id, hostname, computer_model, serial_number, category,
          campus, floor, location, purchase_date, purchase_price_usd,
          disposal_method, disposal_status, disposal_value_usd, recipient, reason, notes,
          disposed_by, disposed_at, approved_by, approved_at)
         VALUES ($1,NULL,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20)",
    )
    .bind(&id)
    .bind(if hostname.is_empty() { model } else { hostname })
    .bind(model)
    .bind(body.serial_number.trim())
    .bind(body.category.trim())
    .bind(body.campus.trim())
    .bind(body.floor.trim())
    .bind(body.location.trim())
    .bind(body.purchase_date.trim())
    .bind(body.purchase_price_usd.filter(|v| v.is_finite() && *v >= 0.0))
    .bind(method)
    .bind(status)
    .bind(body.disposal_value_usd.filter(|v| v.is_finite() && *v >= 0.0))
    .bind(body.recipient.trim())
    .bind(body.reason.trim())
    .bind(body.notes.trim())
    .bind(&claims.username)
    .bind(now)
    .bind(approved_by)
    .bind(approved_at)
    .execute(&state.db)
    .await?;

    audit(
        &state,
        &claims.username,
        "inventory.dispose_manual",
        &format!("{hostname} ({method}, {status})"),
    )
    .await;
    state.broadcast(json!({ "type": "inventory_changed" }));
    Ok(Json(json!({ "ok": true, "id": id, "disposal_status": status })))
}

#[derive(Deserialize)]
pub struct ApproveDisposalInput {
    #[serde(default)]
    pub move_to_trash: bool,
    #[serde(default)]
    pub notes: Option<String>,
}

pub async fn approve_disposal(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
    body: Option<Json<ApproveDisposalInput>>,
) -> ApiResult<Value> {
    require_operator(&claims)?;
    let existing = sqlx::query_as::<_, DisposalRow>(
        "SELECT * FROM inventory_disposals WHERE id = $1",
    )
    .bind(&id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound("disposal record not found".into()))?;

    let now = openendpoint_common::now_ms();
    let input = body.map(|b| b.0);
    let next_notes = input
        .as_ref()
        .and_then(|i| i.notes.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&existing.notes);

    sqlx::query(
        "UPDATE inventory_disposals
         SET disposal_status = 'disposed', approved_by = $1, approved_at = $2, notes = $3
         WHERE id = $4",
    )
    .bind(&claims.username)
    .bind(now)
    .bind(next_notes)
    .bind(&id)
    .execute(&state.db)
    .await?;

    // Keep device cleanly out of Active Inventory via disposed_at (do not move into Trash auto-destruct)
    if let Some(ref agent_id) = existing.source_agent_id {
        let _ = sqlx::query(
            "UPDATE agents SET disposed_at = COALESCE(disposed_at, $1), trashed_at = NULL, disabled = TRUE WHERE id = $2",
        )
        .bind(now)
        .bind(agent_id)
        .execute(&state.db)
        .await;
    }

    audit(
        &state,
        &claims.username,
        "inventory.disposal_approve",
        &format!("{} ({})", existing.hostname, existing.disposal_method),
    )
    .await;
    state.broadcast(json!({ "type": "inventory_changed" }));
    Ok(Json(json!({ "ok": true, "disposal_status": "disposed" })))
}

/// Return a disposed/pending device back into Active Inventory (in case of mistake or device reused).
pub async fn return_disposal_to_inventory(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
) -> ApiResult<Value> {
    require_operator(&claims)?;
    let existing = sqlx::query_as::<_, DisposalRow>(
        "SELECT * FROM inventory_disposals WHERE id = $1",
    )
    .bind(&id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound("disposal record not found".into()))?;

    let mut restored_agent = false;
    if let Some(ref agent_id) = existing.source_agent_id {
        let res = sqlx::query(
            "UPDATE agents
             SET disposed_at = NULL, trashed_at = NULL, trashed_by = '', trash_reason = '',
                 self_destruct_requested_at = NULL, disabled = FALSE
             WHERE id = $1",
        )
        .bind(agent_id)
        .execute(&state.db)
        .await?;
        if res.rows_affected() > 0 {
            restored_agent = true;
            if let Ok(Some((key_hash,))) =
                sqlx::query_as::<_, (String,)>("SELECT agent_key_hash FROM agents WHERE id = $1")
                    .bind(agent_id)
                    .fetch_optional(&state.db)
                    .await
            {
                state.cache.del(&format!("oe:agent_auth:{key_hash}")).await;
            }
            state.broadcast(json!({ "type": "agent_updated", "agent_id": agent_id }));
        }
    }

    sqlx::query("DELETE FROM inventory_disposals WHERE id = $1")
        .bind(&id)
        .execute(&state.db)
        .await?;

    audit(
        &state,
        &claims.username,
        "inventory.disposal_return",
        &existing.hostname,
    )
    .await;
    state.broadcast(json!({ "type": "inventory_changed" }));
    Ok(Json(json!({
        "ok": true,
        "restored_agent": restored_agent,
    })))
}

#[derive(Deserialize)]
pub struct UpdateDisposalInput {
    pub disposal_method: Option<String>,
    pub disposal_status: Option<String>,
    pub disposal_value_usd: Option<f64>,
    pub recipient: Option<String>,
    pub reason: Option<String>,
    pub notes: Option<String>,
}

pub async fn update_disposal(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
    Json(body): Json<UpdateDisposalInput>,
) -> ApiResult<Value> {
    require_operator(&claims)?;
    let existing = sqlx::query_as::<_, DisposalRow>(
        "SELECT * FROM inventory_disposals WHERE id = $1",
    )
    .bind(&id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound("disposal record not found".into()))?;

    let method = body
        .disposal_method
        .as_deref()
        .map(normalize_disposal_method)
        .unwrap_or(existing.disposal_method.as_str());
    let status = body
        .disposal_status
        .as_deref()
        .map(normalize_disposal_status)
        .unwrap_or(existing.disposal_status.as_str());
    let now = openendpoint_common::now_ms();
    let (approved_by, approved_at): (String, Option<i64>) = if status == "disposed" {
        if existing.approved_at.is_some() {
            (existing.approved_by.clone(), existing.approved_at)
        } else {
            (claims.username.clone(), Some(now))
        }
    } else {
        (String::new(), None)
    };
    let val = body
        .disposal_value_usd
        .filter(|v| v.is_finite() && *v >= 0.0)
        .or(existing.disposal_value_usd);
    let recipient = body.recipient.as_deref().map(str::trim).unwrap_or(&existing.recipient);
    let reason = body.reason.as_deref().map(str::trim).unwrap_or(&existing.reason);
    let notes = body.notes.as_deref().map(str::trim).unwrap_or(&existing.notes);

    sqlx::query(
        "UPDATE inventory_disposals
         SET disposal_method = $1, disposal_status = $2, approved_by = $3, approved_at = $4,
             disposal_value_usd = $5, recipient = $6, reason = $7, notes = $8
         WHERE id = $9",
    )
    .bind(method)
    .bind(status)
    .bind(&approved_by)
    .bind(approved_at)
    .bind(val)
    .bind(recipient)
    .bind(reason)
    .bind(notes)
    .bind(&id)
    .execute(&state.db)
    .await?;

    state.broadcast(json!({ "type": "inventory_changed" }));
    Ok(Json(json!({ "ok": true, "disposal_status": status })))
}

pub async fn delete_disposal(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
) -> ApiResult<Value> {
    crate::auth::require_admin(&claims)?;
    let res = sqlx::query("DELETE FROM inventory_disposals WHERE id = $1")
        .bind(&id)
        .execute(&state.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound("disposal record not found".into()));
    }
    audit(&state, &claims.username, "inventory.disposal_delete", &id).await;
    state.broadcast(json!({ "type": "inventory_changed" }));
    Ok(Json(json!({ "ok": true })))
}
