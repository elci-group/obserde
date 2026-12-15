# Obserde

Obserde is a schema-first Rust workspace for defining versioned data contracts, validating values and encoding them deterministically. Separate crates let consumers use these pieces independently.

## Workspace map

| Crate | Purpose |
| --- | --- |
| [obserde-core](crates/obserde-core) | Contract identity and schema versions |
| [obserde-schema](crates/obserde-schema) and [obserde-value](crates/obserde-value) | Schema and typed value models |
| [obserde-validate](crates/obserde-validate) | Structural validation |
| [obserde-canonical](crates/obserde-canonical) and [obserde-json](crates/obserde-json) | Canonical representation and JSON encoding |
| [obserde-compat](crates/obserde-compat) and [obserde-migrate](crates/obserde-migrate) | Compatibility checks and migration |
| [obserde-padagonia](crates/obserde-padagonia) | Semantic IDs and a pluggable resolver interface; no live Padagonia server required |

## Develop locally

~~~sh
cargo check --workspace
cargo test --workspace
~~~

See the [workspace manifest](Cargo.toml) for members and dependencies.
