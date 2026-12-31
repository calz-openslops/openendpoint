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
