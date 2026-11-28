# dorm-rag

Optional RAG for [DORM](https://github.com/ngolacloud/dorm). A model marked
`#[derive(Rag)]` (or `@@rag(..)` in `dorm.schema`) is indexed in pgvector and
gains semantic and hybrid search with the **same filters and the same tenant
isolation** as any other DORM query.

It is strictly opt-in: `dorm-core` never depends on `dorm-rag`, so a project that
does not use RAG sees an unchanged core dependency graph and an unchanged
`ModelMeta`. See [ADR 0019](https://github.com/ngolacloud/dorm/blob/main/docs/adr/0019-rag.md).

```rust
use dorm_core::prelude::*;
use dorm_rag::Rag;

#[derive(Model, Rag, Debug, Clone)]
#[model(table = "tickets", tenant_scoped)]
#[rag(fields = ["title", "body"], embedder = "default", metadata = ["status"])]
pub struct Ticket {
    #[field(primary_key)]
    pub id: i64,
    pub title: String,
    pub body: String,
    pub status: String,
}
```

This crate is being delivered in bricks (ADR 0019). Brick 1 — the declaration
(`RagMeta`, the derive, the `@@rag` schema attribute and validation) — is what is
present today. Storage/migrations, the worker, embedders, search and the CLI
follow.

## Tenant scope and soft delete

Search is a read like any other: the query set's filters are compiled into a
primary-key pre-filter through `dorm_core::scope::compile_select`, the seam that
adds the ambient tenant and the soft-delete filter (ADR 0021, ADR 0033).

- On a `tenant_scoped` model, run searches inside `dorm_core::db::with_tenant`.
  With no tenant in scope a search is refused with `Error::TenantScopeMissing`
  rather than reading every tenant; the audited `db::with_system_scope` is the
  only cross-tenant escape.
- On a `#[model(soft_delete)]` model, soft-deleted rows are never returned, even
  while their chunks are still in the shadow table; `db::with_deleted` opts in.

## Indexing notes

The shadow table (`dorm_rag_<table>`) is an index, not a source of truth:

- The worker rewrites only the chunks it re-embeds (by content hash). A change
  that leaves the rendered document unchanged — only a `metadata` column, such as
  a permission or tenant column — is enqueued but rewrites no chunk, so the
  metadata copied into the shadow table goes stale. Search filters on the model
  table, so it is unaffected; anything else filtering on the shadow copies must
  read the model row instead.
- The UPDATE trigger fires only when a watched column (a RAG field or a
  `metadata` column) changes value. A change to any other column (`deleted_at`,
  say) or a no-op UPDATE (same values) does not enqueue a re-index. That is
  intended.
