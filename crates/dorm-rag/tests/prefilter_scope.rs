//! The pk pre-filter behind RAG search and the MCP aggregates compiles through
//! the scope seam (ngolacloud/dorm#50): the ambient tenant is folded in for a
//! `tenant_scoped` model (fail-closed without one), and soft-deleted rows are
//! hidden. Pure — `pk_subquery` compiles and never connects — so this runs in
//! the offline suite (`make check`).

use dorm_core::compiler::Plan;
use dorm_core::db;
use dorm_core::error::Error;
use dorm_core::expr::Q;
use dorm_core::model::Model;
use dorm_core::value::Value;
use dorm_derive::Model;
use dorm_rag::search::pk_subquery;

#[derive(Model, Debug, Clone)]
#[model(table = "scope50_docs", tenant_scoped, soft_delete)]
#[allow(dead_code)]
struct ScopedDoc {
    #[field(primary_key)]
    id: i64,
    #[field(column_type = "text")]
    tenant: String,
    title: String,
    deleted_at: Option<String>,
}

#[derive(Model, Debug, Clone)]
#[model(table = "scope50_plain")]
#[allow(dead_code)]
struct PlainDoc {
    #[field(primary_key)]
    id: i64,
    title: String,
}

fn filtered_plan() -> Plan {
    let mut plan = Plan::new(ScopedDoc::meta());
    plan.filters
        .push(Q::new("title".to_string(), Value::Text("hello".into())));
    plan
}

#[tokio::test]
async fn the_prefilter_of_a_tenant_scoped_model_fails_closed_without_a_tenant() {
    match pk_subquery(&filtered_plan()) {
        Err(Error::TenantScopeMissing(name)) => assert_eq!(name, "ScopedDoc"),
        other => panic!("expected TenantScopeMissing, got {other:?}"),
    }
}

#[tokio::test]
async fn the_prefilter_carries_the_ambient_tenant_and_hides_soft_deleted_rows() {
    let sql = db::with_tenant("acme", async { pk_subquery(&filtered_plan()) })
        .await
        .expect("compiles under a tenant");
    let text = sql.text.as_str();
    assert!(text.contains("\"tenant\" = $2"), "tenant predicate: {text}");
    assert!(
        text.contains("\"deleted_at\" IS NULL"),
        "soft-delete filter: {text}"
    );
    assert_eq!(
        sql.params,
        vec![Value::Text("hello".into()), Value::Text("acme".into())],
        "the caller's filter first, then the tenant"
    );
}

#[tokio::test]
async fn with_deleted_and_system_scope_are_the_explicit_opt_outs() {
    // `with_deleted`: the tenant still applies, the soft-delete filter does not.
    let sql = db::with_tenant(
        "acme",
        db::with_deleted(async { pk_subquery(&filtered_plan()) }),
    )
    .await
    .expect("compiles");
    assert!(sql.text.contains("\"tenant\" = $2"), "{}", sql.text);
    assert!(!sql.text.contains("deleted_at"), "{}", sql.text);

    // `with_system_scope`: the audited cross-tenant escape — no tenant predicate,
    // and still no deleted rows.
    let sql = db::with_system_scope(async { pk_subquery(&filtered_plan()) })
        .await
        .expect("compiles under system scope");
    assert!(!sql.text.contains("\"tenant\""), "{}", sql.text);
    assert!(sql.text.contains("\"deleted_at\" IS NULL"), "{}", sql.text);
    assert_eq!(sql.params, vec![Value::Text("hello".into())]);
}

#[tokio::test]
async fn an_unscoped_model_compiles_as_before() {
    let sql = pk_subquery(&Plan::new(PlainDoc::meta())).expect("no scope needed");
    assert!(sql.text.starts_with("SELECT"), "{}", sql.text);
    assert!(!sql.text.contains("WHERE"), "{}", sql.text);
    assert!(sql.params.is_empty());
}
