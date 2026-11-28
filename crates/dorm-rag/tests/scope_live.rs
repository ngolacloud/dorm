//! Live proof that RAG search honours the scope seam (ngolacloud/dorm#50): on a
//! `tenant_scoped`, soft-delete model a search reads only the tenant in scope,
//! refuses (fail-closed) with no tenant, and never returns a soft-deleted row —
//! the same guards as any other read (ADR 0021, ADR 0033).
//!
//! Embeds with the deterministic [`HashEmbedder`], so it needs no model server —
//! only a pgvector database. Skips without a DSN.
//!
//! ```bash
//! DELONIX_ORM_DSN='host=localhost port=5433 user=dorm password=dorm dbname=dorm_rag' \
//!   cargo test -p dorm-rag --test scope_live -- --nocapture
//! ```

use dorm_core::db;
use dorm_core::error::Error;
use dorm_core::model::Model;
use dorm_core::value::Value;
use dorm_derive::Model;
use dorm_migrations::ddl::{self, Backend};
use dorm_rag::embedder::HashEmbedder;
use dorm_rag::worker::{run_once, WorkerConfig};
use dorm_rag::{install_embedder, semantic_search, Rag, RagQuerySetExt, SearchOptions};

const DIM: u32 = 32;
const QUERY: &str = "reset my email password";

#[derive(Model, Rag, Debug, Clone)]
#[model(table = "scope50_tickets", tenant_scoped, soft_delete)]
#[rag(fields = ["title"], metadata = ["tenant"])]
#[allow(dead_code)]
struct Scope50Ticket {
    #[field(primary_key)]
    id: i64,
    #[field(column_type = "text")]
    tenant: String,
    title: String,
    deleted_at: Option<String>,
}

async fn insert(tenant: &str, title: &str) -> String {
    db::fetch(
        "INSERT INTO scope50_tickets (tenant, title) VALUES ($1, $2) RETURNING id::text",
        &[Value::Text(tenant.into()), Value::Text(title.into())],
    )
    .await
    .expect("insert")[0]
        .try_get::<String>(0)
        .expect("id")
}

/// The pks a dynamic search returns, in score order.
async fn search_pks() -> dorm_core::Result<Vec<String>> {
    let opts = SearchOptions {
        limit: 10,
        ..SearchOptions::default()
    };
    Ok(semantic_search("Scope50Ticket", QUERY, &[], &opts)
        .await?
        .into_iter()
        .map(|r| r.pk)
        .collect())
}

#[tokio::test]
async fn search_is_tenant_scoped_fails_closed_and_hides_soft_deleted_rows() {
    let Ok(dsn) = std::env::var("DELONIX_ORM_DSN").or_else(|_| std::env::var("PAAS_DATABASE_URL"))
    else {
        eprintln!("skipped: set DELONIX_ORM_DSN to a pgvector database");
        return;
    };
    std::env::set_var(db::DSN_ENV, &dsn);

    db::run_ddl("DROP TABLE IF EXISTS scope50_tickets CASCADE")
        .await
        .ok();
    let _ = db::run_ddl(
        &dorm_rag::migrations::down_for_registered(DIM, Backend::Postgres)
            .unwrap()
            .join(";\n"),
    )
    .await;
    db::run_ddl(&ddl::schema_for(&[Scope50Ticket::meta()]).unwrap())
        .await
        .expect("model table");
    db::run_ddl(
        &dorm_rag::migrations::up_for_registered(DIM, Backend::Postgres)
            .unwrap()
            .join(";\n"),
    )
    .await
    .expect("rag up");
    db::run("TRUNCATE dorm_rag_outbox", &[])
        .await
        .expect("truncate");
    install_embedder(HashEmbedder::new(DIM));

    // globex holds the exact query text, so it outranks every acme row: before
    // the fix it filled the top of an acme search.
    let globex = insert("globex", QUERY).await;
    let acme_live = insert("acme", "reset my email password, please").await;
    let acme_gone = insert("acme", "reset my email password now").await;

    let stats = run_once(&HashEmbedder::new(DIM), &WorkerConfig::default())
        .await
        .expect("worker");
    assert_eq!(stats.upserts, 3, "indexed three records: {stats:?}");

    // Soft-delete one acme row the way the ORM does — stamp `deleted_at`. The
    // column is not watched by the RAG trigger, so nothing is re-indexed and its
    // chunks stay in the shadow table: only the search pre-filter can hide it.
    db::run(
        "UPDATE scope50_tickets SET deleted_at = now()::text WHERE id::text = $1",
        &[Value::Text(acme_gone.clone())],
    )
    .await
    .expect("soft delete");

    // (1) Dynamic search under acme: acme's live row only — never globex's,
    // never the soft-deleted one.
    let pks = db::with_tenant("acme", search_pks())
        .await
        .expect("acme search");
    assert_eq!(pks, vec![acme_live.clone()], "acme sees only its live row");

    // (2) Typed search under acme with limit 1: the one slot goes to acme's row.
    // (Before the fix globex took the slot and hydration, which is scoped, then
    // dropped it — an empty result.)
    let hits = db::with_tenant(
        "acme",
        Scope50Ticket::objects()
            .all()
            .semantic(QUERY)
            .limit(1)
            .search_with(&HashEmbedder::new(DIM)),
    )
    .await
    .expect("typed acme search");
    assert_eq!(hits.len(), 1, "one hit");
    assert_eq!(hits[0].item.id.to_string(), acme_live);
    assert_eq!(hits[0].item.tenant, "acme");

    // (3) No tenant in scope: refused, not a read of every tenant.
    match search_pks().await {
        Err(Error::TenantScopeMissing(model)) => assert_eq!(model, "Scope50Ticket"),
        other => panic!("expected TenantScopeMissing with no tenant, got {other:?}"),
    }
    match Scope50Ticket::objects()
        .all()
        .semantic(QUERY)
        .search_with(&HashEmbedder::new(DIM))
        .await
    {
        Err(Error::TenantScopeMissing(_)) => {}
        other => panic!("expected TenantScopeMissing (typed), got {other:?}"),
    }

    // (4) The explicit opt-ins still work: `with_deleted` reveals the stamped
    // row (tenant still applied) ...
    let mut pks = db::with_tenant("acme", db::with_deleted(search_pks()))
        .await
        .expect("with_deleted search");
    pks.sort();
    let mut want = vec![acme_live.clone(), acme_gone.clone()];
    want.sort();
    assert_eq!(pks, want, "with_deleted: both acme rows, still no globex");

    // ... and the audited system scope crosses tenants (deleted rows still hidden).
    let mut pks = db::with_system_scope(search_pks())
        .await
        .expect("system-scope search");
    pks.sort();
    let mut want = vec![globex, acme_live];
    want.sort();
    assert_eq!(pks, want, "system scope: every tenant's live rows");

    db::run_ddl("DROP TABLE IF EXISTS scope50_tickets CASCADE")
        .await
        .ok();
}
