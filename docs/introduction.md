# DORM — the Delonix ORM

> **DORM is archived (26 December 2026). It gets no more releases, fixes or support.**
>
> - **What still works:** the published crates stay on crates.io, and this repository and its
>   guide stay online, read-only. A project that uses them keeps building.
> - **Known defect, not fixed:** two concurrent saves of the same version of a row can both report
>   success, and one of them is lost. If that can happen to you, lock the row first, in the same
>   transaction, with SQL (`SELECT … FOR UPDATE`). The
>   [decision record](https://ngolacloud.github.io/seiva/adr/0063-native-orm-over-sqlx/) lists others.
> - **What replaces it:** [`seiva::orm`](https://ngolacloud.github.io/seiva/dorm/), a module of the
>   [Seiva](https://github.com/ngolacloud/seiva) framework. It keeps the query API, runs on sqlx and speaks
>   PostgreSQL only. It is experimental, and on crates.io since `seiva` 0.7.0, with the feature `orm`.
> - **How to move:** follow
>   [From the published DORM](https://ngolacloud.github.io/seiva/howto/switch-to-dorm/#from-the-published-dorm).
>   The history of migrations does not carry over, and SQLite and MySQL have no path.
> - **If you stay:** the licence lets you fork it.

A **Django-shaped, compile-time-typed ORM for PostgreSQL**, built on
[`tokio-postgres`](https://docs.rs/tokio-postgres). You write models as plain
Rust structs; DORM gives you a lazy, chainable `QuerySet`, a migration generator
that reads your models, a connection pool, and a project CLI in the spirit of
Prisma — with **no value ever formatted into SQL** and **no identifier a caller
can invent**.

```rust
use dorm_core::prelude::*;
use dorm_derive::Model;

#[derive(Model, Debug, Clone)]
#[model(table = "authors", ordering = "name")]
struct Author {
    #[field(primary_key)]
    id: i64,
    #[field(unique, max_length = 120)]
    name: String,
}

// Typed, lazy, reusable — nothing runs until you await a terminal method.
let newest = Author::objects()
    .filter(author::name.icontains("ada"))
    .order_by([author::name.asc()])
    .limit(10)
    .all()
    .await?;
```

## Two faces, one model set

- **The library** — `dorm-core` + `dorm-derive`: the typed `QuerySet` your
  application code calls. Start at [Installation](installation.md) and
  [Use DORM in an existing project](existing-project.md), then
  [Models](models.md) and [Making queries](queries.md).
- **The CLI** — `dorm` (`cargo install dorm-cli`): scaffolds a project, compiles
  a Prisma-style [`dorm.schema`](schema.md) to Rust models, runs
  [migrations](migrations.md), diagnoses a live database, and opens
  [**DORM Studio**](studio.md) — a web UI to browse and edit your data.

Both read the **same model metadata**, so the schema, the rules and the
performance are shared between them.

## Why compile-time

DORM resolves every table, column and relation against your compiled models, at
compile time. A typo is a build error, not a runtime surprise; a value is always
a bound parameter (`$1`), never spliced into SQL; and an identifier only exists
if a model declares it. The safety is the same whether you call the typed API,
type a query into the [shell](cli-contract.md#commands), or edit a row in
[Studio](studio.md).

## Install

```sh
cargo install dorm-cli        # the `dorm` binary
dorm init blog                # scaffold a project
```

The libraries are on crates.io: `dorm-core`, `dorm-derive`, `dorm-migrations`,
and `dorm-studio`.

## Where to go next

- **[Installation](installation.md)** — install the CLI and the library.
- **[Start a new project](quickstart.md)** — scaffold with `dorm init`.
- **[Use DORM in an existing project](existing-project.md)** — add DORM as a crate.
- **[The schema](schema.md)** — the `dorm.schema` reference.
- **[Making queries](queries.md)** — the whole `QuerySet` API.
- **[Migrations](migrations.md)** — version and apply schema changes.
- **[Connection & transactions](connection-and-transactions.md)** — the pool,
  the DSN, read-only mode, `atomic`.
- **[The CLI](cli-contract.md)** — every `dorm` command.
- **[DORM Studio](studio.md)** — the web UI.
