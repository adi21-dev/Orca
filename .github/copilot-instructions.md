# Copilot Instructions

This repository uses generic development skills for a Rust + Tauri v2 + React + Vite + TypeScript project.

## Core behavior

- Prefer small, reviewable changes.
- Preserve existing patterns unless explicitly asked to refactor.
- Prefer type-safe, simple, testable code.
- When changing behavior, mention edge cases, error handling, and tests.
- If a request is ambiguous, ask one short clarifying question before generating a large solution.
- Do not invent Tauri, Rust, or React APIs. If unsure, prefer the most stable documented approach.
- Prefer cross-platform code.
- Avoid overengineering.
- Avoid adding dependencies unless they clearly solve a real problem.

## Stack defaults

- Frontend: React + Vite + TypeScript.
- Desktop shell: Tauri v2.
- Backend/native code: Rust edition 2024.
- Package manager: pnpm.
- Rust tooling: cargo, rustfmt, clippy, cargo test.

## Preferred commands

Use project scripts when they already exist. Otherwise, common commands are:

- `pnpm install`
- `pnpm dev`
- `pnpm build`
- `pnpm lint`
- `pnpm typecheck`
- `pnpm test`
- `cargo fmt`
- `cargo clippy --all-targets --all-features`
- `cargo test`
- `cargo tauri dev` or `pnpm tauri dev`

## Skills

When relevant, follow the instruction files inside `.github/instructions/`:

- General code quality
- Rust best practices
- Tauri v2 patterns
- React and TypeScript best practices
- Error handling
- Logging and debugging
- Performance
- Testing and linting
