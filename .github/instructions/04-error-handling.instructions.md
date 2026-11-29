---
applyTo: "**/*.{rs,ts,tsx,js,jsx}"
---

# Error Handling Standards

## General error handling

- Fail fast internally.
- Recover gracefully at boundaries.
- Do not swallow errors silently.
- Distinguish expected user-facing errors from unexpected internal errors.
- Show users a clear message.
- Keep technical details available for debugging, not exposed unnecessarily.
- Add tests for important failure paths.

## Rust error handling

- Prefer `Result<T, E>` for fallible operations.
- Prefer typed errors over string errors.
- Use `?` to propagate errors.
- Add context when mapping errors if the cause is not obvious.
- Avoid `unwrap()` and `expect()` outside tests or provably safe code.
- Do not use panics for normal control flow.
- Prefer `thiserror` for reusable error types.
- Use `anyhow` cautiously, mainly for app-level composition.

## Tauri error handling

- Tauri commands must return errors that can be serialized.
- User-facing error messages should be safe and understandable.
- Do not leak sensitive system details in IPC error messages.
- Log detailed errors in Rust.
- Return a stable error shape to the frontend when practical.

## TypeScript error handling

- Prefer throwing `Error` objects, not strings.
- Prefer typed result objects for expected failure cases.
- Catch errors at boundaries: IPC calls, form submission, data loading, event handlers.
- Do not use empty `catch` blocks.
- If an error is ignored, explain why.
- Show fallback UI when an operation can fail.

## UI error behavior

- Show concise user-friendly messages.
- Provide retry actions when appropriate.
- Preserve user input when submission fails.
- Do not block the whole UI for a recoverable error.
