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
that reads your models, and a connection pool — with **no value ever formatted
into SQL** and **no identifier a caller can invent**.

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

## Documentation

- **Guide** (this book): <https://ngolacloud.github.io/dorm/> — schema, models,
  queries, migrations, transactions, the CLI and Studio.
- **API reference**: generated per release on [docs.rs](https://docs.rs) —
  [`dorm-core`](https://docs.rs/dorm-core/latest/dorm_core/),
  [`dorm-derive`](https://docs.rs/dorm-derive/latest/dorm_derive/),
  [`dorm-migrations`](https://docs.rs/dorm-migrations/latest/dorm_migrations/),
  [`dorm-schema`](https://docs.rs/dorm-schema/latest/dorm_schema/),
  [`dorm-cli`](https://docs.rs/dorm-cli/latest/dorm_cli/),
  [`dorm-studio`](https://docs.rs/dorm-studio/latest/dorm_studio/).

## Why DORM

- **Two front ends, one compiler.** The typed API (`author::name.eq("ada")`) and
  a string-keyed dynamic API (`.filter_str("name__icontains", "ada")`) build the
  *same* query plan. The dynamic one is safe to hand to a REPL because it can
  only name tables and columns the derive macro put in the binary.
- **Safe by construction.** Every value travels as a bound `$n` parameter; every
  identifier is a `&'static str` the macro emitted. SQL injection is not a bug
  you can write.
- **Migrations from metadata.** `dorm-migrations` reads the same `ModelMeta` the
  queries read and generates the DDL — you review the SQL before it runs.
- **Independent.** These crates carry no application or business code. Any Rust
  program can depend on `dorm-core` alone. (See [the example](crates/dorm-example).)

## The crates

| Crate | What it is |
|---|---|
| [`dorm-core`](crates/dorm-core) | `QuerySet`/`Manager`, the compiler, `Value`, the registry, the pool and transactions |
| [`dorm-derive`](crates/dorm-derive) | `#[derive(Model)]` — turns a struct into a model and emits its typed field handles |
| [`dorm-migrations`](crates/dorm-migrations) | DDL generation, the schema autodetector, and the versioned migrator |
| [`dorm-models`](crates/dorm-models) | The ORM's **own** example models, used to pin the generated SQL in snapshot tests |
| [`dorm-example`](crates/dorm-example) | A standalone ~40-line blog using only `dorm-*` — the independence proof |
| [`dorm-shell`](crates/dorm-shell) | The `dorm-shell` REPL — enumerates the linked models and runs string-typed queries live |

## DORM with frameworks

DORM is the **data-source layer** — one database, one transaction, one process.
A backend framework can build its service, distribution and domain layers on top,
driving DORM through its library API rather than its CLI. The boundary — what
belongs to the ORM and what belongs to the framework — is fixed in
[ADR 0054](docs/adr/0054-orm-boundary.md). A framework consumes DORM like this:

- **Programmatic configuration.** A framework hands DORM its DSN, replicas, TLS,
  pool and cursor key by API; the library reads no environment variables (only
  the CLI reads `DELONIX_ORM_DSN`).
- **Explicit sessions, no global default.** Open a session per module and per
  request with `with_session`/`connect_schema`; the framework never relies on the
  process-global handle.
- **Typed results, not printed text.** Everything the `dorm` CLI does is a public
  library function returning a typed result: migrations (`plan`/`apply`/`status`/
  `lint`), schema (`parse`/`validate`/`generate` + a schema-metadata API), the
  embeddable shell and the Studio `Router` the framework mounts behind its own
  auth.
- **One-shot, framework-owned loops.** DORM gives one-pass operations (`relay` a
  batch, `run_once`); the framework owns the loop, scheduling, shutdown and
  metrics around them.
- **Optional transactional support as ports.** `dorm-outbox`, `dorm-jobs` and
  `dorm-eventstore` implement the ports the framework defines; `dorm-core` never
  depends on them.

The dependency is one-way: a framework depends on DORM, never the reverse.

**Projects using DORM:** [`dorm-example`](crates/dorm-example) (the in-repo
independence proof). Frameworks built on DORM are listed here as they adopt it.

## Install

The crates are on [crates.io](https://crates.io). Install the CLI:

```sh
cargo install dorm-cli        # the `dorm` binary
dorm init blog                # scaffold a project
```

Or add the library to a Cargo project:

```toml
[dependencies]
dorm-core = "0.6"
dorm-derive = "0.3"
dorm-migrations = "0.7"       # add when you generate or apply schema
```

A crate that only **defines models** needs `dorm-core` and `dorm-derive`. See the
[Installation guide](https://ngolacloud.github.io/dorm/installation.html) for the
full story.

## The guides

The full book is at **<https://ngolacloud.github.io/dorm/>**. The main pages:

| Guide | Covers |
|---|---|
| [Installation](https://ngolacloud.github.io/dorm/installation.html) | Install the CLI and the library crates; requirements and the DSN |
| [Start a new project](https://ngolacloud.github.io/dorm/quickstart.html) | Scaffold with `dorm init`: schema → generate → push → query → Studio |
| [Use DORM in an existing project](https://ngolacloud.github.io/dorm/existing-project.html) | Add DORM as a crate to a Cargo project you already have |
| [The schema](https://ngolacloud.github.io/dorm/schema.html) · [Models](https://ngolacloud.github.io/dorm/models.html) · [Making queries](https://ngolacloud.github.io/dorm/queries.html) | The `dorm.schema` syntax, the generated models, and the whole `QuerySet` API |
| [Migrations](https://ngolacloud.github.io/dorm/migrations.html) · [Connection & transactions](https://ngolacloud.github.io/dorm/connection-and-transactions.html) | Versioning the schema; the pool, read-only mode and `atomic` |
| [Managing your database](https://ngolacloud.github.io/dorm/managing-the-database.html) · [DORM Studio](https://ngolacloud.github.io/dorm/studio.html) | Inspect, migrate and browse; the web UI |
| [CLI reference](https://ngolacloud.github.io/dorm/cli-contract.html) | Every `dorm` command and its status |

Editor and shell integration (VS Code highlighting, `bat`, completions) is in
[`editors/`](editors).

## Try it without a database

```console
$ cargo run -p dorm-example
```

prints the generated schema, the initial migration, and a typed query's SQL —
none of which touches a database.

## The dynamic REPL

`dorm-shell` is the string-keyed front end in person: a REPL that lists the
models the linker gathered and runs queries typed as text against a live
database.

```console
$ DELONIX_ORM_DSN='host=/var/run/postgresql user=me dbname=throwaway' cargo run -p dorm-shell
dorm> :models
dorm> Tenant slug__startswith=ac limit=5
dorm> Tenant apps__name__icontains=api      # a reverse relation, by related_name
```

`:models` works with no database; a query needs one. Every filter key is one
`filter_str`, resolved through the registry before any SQL exists.

## Contributing

`make check` is the whole gate — `cargo fmt --check`, `cargo clippy -D warnings`,
and the test suite — and it is exactly what CI runs. See
[CONTRIBUTING.md](CONTRIBUTING.md).

By participating you agree to our [Code of Conduct](CODE_OF_CONDUCT.md). If you
find a security vulnerability (SQL injection, tenant-isolation bypass, credential
or data leakage), please report it privately — see [SECURITY.md](SECURITY.md).

## License

Open-sourced per ADR 0073 and **dual-licensed** under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option — the Rust ecosystem convention. The crates `dorm-core`,
`dorm-derive`, `dorm-migrations`, `dorm-schema`, `dorm-cli` and `dorm-studio` are
published to [crates.io](https://crates.io/crates/dorm-core) (and documented on
[docs.rs](https://docs.rs/dorm-core)); `dorm-models`, `dorm-example` and
`dorm-shell` are example/internal and stay unpublished.

Unless you explicitly state otherwise, any contribution you intentionally submit
for inclusion shall be dual-licensed as above, without any additional terms.
