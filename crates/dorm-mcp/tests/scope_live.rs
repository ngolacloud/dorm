//! Live proof that the MCP `count`/`aggregate` tools honour the scope seam
//! (ngolacloud/dorm#50): on a `tenant_scoped`, soft-delete model they count only
//! the tenant in scope, refuse (fail-closed) with no tenant, and never count a
//! soft-deleted row — the same rows a `query` would return.
//!
//! Needs a DSN (no Ollama — nothing is embedded); skips otherwise.
//!
//! ```bash
//! DELONIX_ORM_DSN='host=localhost port=5433 user=dorm password=dorm dbname=dorm_rag' \
//!   cargo test -p dorm-mcp --test scope_live -- --nocapture
//! ```

use dorm_core::db;
use dorm_core::model::Model;
use dorm_core::value::Value;
use dorm_derive::Model;
use dorm_mcp::{handle_message, ServerConfig};
use dorm_migrations::ddl;
use serde_json::{json, Value as Json};

#[derive(Model, Debug, Clone)]
#[model(table = "scope50_mcp_notes", tenant_scoped, soft_delete)]
#[allow(dead_code)]
struct Scope50Note {
    #[field(primary_key)]
    id: i64,
    #[field(column_type = "text")]
    tenant: String,
    points: i64,
    deleted_at: Option<String>,
}

/// Call a tool, returning `isError` and the parsed payload (or the message text).
async fn call(cfg: &ServerConfig, name: &str, args: Json) -> (bool, Json) {
    let line = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": name, "arguments": args }
    })
    .to_string();
    let out = handle_message(cfg, &line).await.expect("response");
    let v: Json = serde_json::from_str(&out).unwrap();
    let is_error = v["result"]["isError"].as_bool().unwrap();
    let text = v["result"]["content"][0]["text"].as_str().unwrap();
    let payload = text
        .find('{')
        .and_then(|i| serde_json::from_str(&text[i..]).ok())
        .unwrap_or(json!({ "message": text }));
    (is_error, payload)
}

async fn insert(tenant: &str, points: i64, deleted: bool) {
    db::run(
        "INSERT INTO scope50_mcp_notes (tenant, points, deleted_at) \
         VALUES ($1, $2, CASE WHEN $3 THEN now()::text END)",
        &[
            Value::Text(tenant.into()),
            Value::I64(points),
            Value::Bool(deleted),
        ],
    )
    .await
    .expect("insert");
}

fn aggregate_args() -> Json {
    json!({
        "model": "Scope50Note",
        "aggregates": [
            { "op": "count", "alias": "n" },
            { "op": "sum", "field": "points", "alias": "total" },
        ],
    })
}

#[tokio::test]
async fn count_and_aggregate_are_tenant_scoped_fail_closed_and_skip_soft_deleted_rows() {
    let Ok(dsn) = std::env::var("DELONIX_ORM_DSN").or_else(|_| std::env::var("PAAS_DATABASE_URL"))
    else {
        eprintln!("skipped: set DELONIX_ORM_DSN");
        return;
    };
    std::env::set_var(db::DSN_ENV, &dsn);

    db::run_ddl("DROP TABLE IF EXISTS scope50_mcp_notes CASCADE")
        .await
        .ok();
    db::run_ddl(&ddl::schema_for(&[Scope50Note::meta()]).unwrap())
        .await
        .expect("model table");

    // acme: two live rows (1 + 2) and a soft-deleted one (100);
    // globex: a live row (1000) and a soft-deleted one (10000).
    insert("acme", 1, false).await;
    insert("acme", 2, false).await;
    insert("acme", 100, true).await;
    insert("globex", 1000, false).await;
    insert("globex", 10000, true).await;

    // (1) A server bound to a tenant: the soft-deleted acme row is not counted.
    let bound = ServerConfig {
        tenant: Some("acme".into()),
        ..ServerConfig::default()
    };
    let (err, out) = call(&bound, "count", json!({ "model": "Scope50Note" })).await;
    assert!(!err, "{out}");
    assert_eq!(out["count"], json!(2), "server tenant: live acme rows only");
    let (err, out) = call(&bound, "aggregate", aggregate_args()).await;
    assert!(!err, "{out}");
    assert_eq!(out["n"], json!(2), "{out}");
    assert_eq!(out["total"], json!(3), "no deleted points summed: {out}");
    // The same rows a `query` returns.
    let (err, rows) = call(&bound, "query", json!({ "model": "Scope50Note" })).await;
    assert!(!err, "{rows}");
    assert_eq!(rows["count"], json!(2), "{rows}");

    // (2) An unbound server running under the host's ambient tenant: the
    // aggregate is constrained to it, exactly like `query` — never globex's rows.
    let unbound = ServerConfig::default();
    let (err, out) = db::with_tenant(
        "acme",
        call(&unbound, "count", json!({ "model": "Scope50Note" })),
    )
    .await;
    assert!(!err, "{out}");
    assert_eq!(
        out["count"],
        json!(2),
        "ambient tenant: live acme rows only"
    );
    let (err, out) = db::with_tenant("acme", call(&unbound, "aggregate", aggregate_args())).await;
    assert!(!err, "{out}");
    assert_eq!(out["total"], json!(3), "no other tenant's points: {out}");

    // (3) No tenant anywhere: refused, like `query` — not a count of every tenant.
    let (err, out) = call(&unbound, "count", json!({ "model": "Scope50Note" })).await;
    assert!(err, "count with no tenant must be refused, got {out}");
    assert!(
        out["message"]
            .as_str()
            .is_some_and(|m| m.contains("no tenant is in scope")),
        "refused as TenantScopeMissing: {out}"
    );
    let (err, out) = call(&unbound, "aggregate", aggregate_args()).await;
    assert!(err, "aggregate with no tenant must be refused, got {out}");
    let (err, _) = call(&unbound, "query", json!({ "model": "Scope50Note" })).await;
    assert!(err, "query with no tenant is refused too");

    // (4) The audited system scope crosses tenants, still without deleted rows.
    let (err, out) = db::with_system_scope(call(&unbound, "aggregate", aggregate_args())).await;
    assert!(!err, "{out}");
    assert_eq!(out["n"], json!(3), "{out}");
    assert_eq!(out["total"], json!(1003), "{out}");

    db::run_ddl("DROP TABLE IF EXISTS scope50_mcp_notes CASCADE")
        .await
        .ok();
}
