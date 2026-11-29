---
applyTo: "**/*"
---

# Testing and Linting

## Testing strategy

Prefer tests for:

- Business logic.
- Pure functions.
- Utility functions.
- Data transformation.
- Error handling.
- Tauri command handlers where possible.
- React hooks and utilities when test infrastructure exists.

## Rust tests

- Put unit tests in `#[cfg(test)]` modules near the code.
- Put integration tests in the `tests/` directory when testing public behavior.
- Test success paths and important failure paths.
- Keep tests deterministic.
- Avoid tests that depend on real network access.
- Mock external dependencies where practical.
- Run relevant tests after changing behavior.

## Frontend tests

- Test utilities and hooks where they contain logic.
- Prefer testing behavior over implementation details.
- Avoid brittle tests that depend on minor DOM structure.
- Mock IPC and network calls.
- Test loading, error, and empty states when relevant.

## Linting and formatting

Before considering work complete, suggest or verify:

- `pnpm lint` if available.
- `pnpm typecheck` if available.
- `pnpm test` if available.
- `cargo fmt` for Rust formatting.
- `cargo clippy --all-targets --all-features` for Rust linting.
- `cargo test` for Rust tests.

## Lint rules

- Do not disable lint rules without a comment explaining why.
- Prefer fixing the root cause over suppressing warnings.
- If a lint warning is a false positive, explain why.
- Keep warnings low. Treat repeated warnings as technical debt.
