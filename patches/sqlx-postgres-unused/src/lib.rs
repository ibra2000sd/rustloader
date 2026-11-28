compile_error!(
    "rustloader replaces sqlx-postgres with an empty stub (see [patch.crates-io] in \
     Cargo.toml); enabling sqlx's postgres backend needs the real crate"
);
