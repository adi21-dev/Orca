---
applyTo: "**/*"
---

# Logging and Debugging

## Logging levels

Use log levels consistently:

- `error`: Something failed and may need user or developer attention.
- `warn`: Something unexpected happened, but the app can continue.
- `info`: Important app lifecycle or user-facing operations.
- `debug`: Detailed information useful during development.
- `trace`: Very verbose low-level detail.

## Rust logging

- Prefer `tracing` or `log` instead of `println!` for runtime logging.
- Use structured fields where practical.
- Include enough context to identify the operation, but not sensitive data.
- Log errors with context: operation name, input identifiers, and cause when useful.
- Do not log secrets, tokens, passwords, or personal data.
- Avoid excessive logging in hot loops.

## Frontend logging

- Prefer a small logger utility instead of scattered `console.log` calls.
- Keep production logs minimal.
- Use `console.error` for real errors.
- Use `console.warn` for recoverable unexpected states.
- Avoid logging full sensitive state objects.

## Tauri debugging

When debugging a Tauri issue, isolate the layer:

1. Frontend state and input.
2. IPC request payload.
3. Rust command parsing.
4. Rust business logic.
5. Rust result or error.
6. Frontend handling of the response.

Add temporary logs at these boundaries if the failure is unclear.

## Debugging behavior

When helping debug:

- Ask for or reproduce the minimal failing case.
- Identify whether the issue is UI, IPC, Rust logic, permissions, or environment.
- Suggest the smallest change that verifies the hypothesis.
- Prefer adding a failing test when the bug is logic-related.
- Avoid large refactors while debugging unless the bug is caused by the structure itself.
