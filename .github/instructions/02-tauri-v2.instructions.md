---
applyTo: "**/*"
---

# Tauri v2 Patterns

Use Tauri v2 conventions, not Tauri v1 conventions.

## IPC rules

- Keep the IPC boundary explicit.
- Prefer typed frontend wrapper functions around Tauri `invoke` calls.
- Avoid scattering raw `invoke` calls across many UI components.
- Validate input before sending it over IPC.
- Validate input again inside Rust commands when the command is publicly reachable.
- Keep IPC payloads small and serializable.
- Avoid sending large objects over IPC when only a small value is needed.
- Prefer request/response commands for actions.
- Prefer events for notifications, streams, or background state changes.

## Rust command rules

- Tauri command arguments should be explicit and typed.
- Tauri command results should be serializable.
- Return user-safe error messages.
- Keep technical error details in logs or structured error fields.
- Keep command handlers thin when possible.
- Put business logic in normal Rust functions that can be tested without Tauri.
- Avoid long-running blocking work on the main thread.
- Use async commands or background tasks for heavy operations.

## State and permissions

- Prefer Tauri managed state over global mutable state.
- Avoid mutable global state unless clearly necessary.
- Prefer least-privilege capabilities and permissions.
- When using filesystem, shell, dialog, notification, or other sensitive APIs, check that the required capability/permission is appropriate.
- Do not enable broad permissions unless required by the feature.

## Debugging Tauri issues

When debugging a Tauri issue, check:

1. Frontend state and input.
2. IPC payload shape and serialization.
3. Rust command signature and argument parsing.
4. Rust error result.
5. Logs from both frontend and Rust.
6. Permissions/capabilities if the API fails unexpectedly.
