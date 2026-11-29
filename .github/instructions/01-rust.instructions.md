---
applyTo: "**/*.rs"
---

# Rust Best Practices

Use modern Rust edition 2024 practices.

## Code style

- Follow `cargo fmt` formatting.
- Keep functions small and focused.
- Prefer immutable values where possible.
- Use clear module boundaries and minimal visibility.
- Prefer `pub(crate)` over `pub` unless public API is required.
- Avoid large `impl` blocks when they can be split logically.
- Prefer standard library solutions before adding crates.

## Correctness

- Avoid `unwrap()` and `expect()` outside tests or provably safe cases.
- Prefer `Result` and the `?` operator for expected failure paths.
- Use typed errors instead of string-only errors where practical.
- Prefer `thiserror` for library-style error types.
- Use `anyhow` only for application-level glue code if appropriate.
- Do not panic for recoverable errors.
- Avoid using `clone()` just to silence the borrow checker. If cloning is necessary, explain why.
- Avoid unsafe code unless there is a strong justification and review comment.

## Async and concurrency

- Do not block async threads.
- Use `spawn_blocking` or appropriate async APIs for blocking work.
- Prefer structured concurrency patterns.
- Be careful with shared mutable state.
- Prefer message passing or owned data over shared mutable references where possible.

## Rust testing

- Add unit tests near the code using `#[cfg(test)]`.
- Test pure logic and error paths.
- Prefer integration tests in `tests/` for public behavior.
- Keep tests deterministic.
- Avoid tests that depend on network, real filesystem state, or timing unless mocked.

## Rust commands

When relevant, suggest:

- `cargo fmt`
- `cargo clippy --all-targets --all-features`
- `cargo test`
