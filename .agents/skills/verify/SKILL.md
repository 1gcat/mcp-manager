---
name: verify
description: >-
  Run the mcp-manager verification gate (cargo fmt, clippy -D warnings, test,
  and release build). Use when finishing a change, before claiming done or
  passing, after Rust edits, or when the user asks to verify, check, lint, or
  run tests.
---

# Verify

## Steps

1. From the repository root, run:

   ```bash
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   cargo build --release
   ```

2. **Completion criterion:** every command exits 0. If any fail, fix the failures and re-run the full gate — do not claim done on a partial pass.

3. Prefer fixing warnings over adding `#[allow(...)]`. Only allow when the lint is a false positive and the reason is documented next to the attribute.
