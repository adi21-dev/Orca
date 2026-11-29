---
applyTo: "**/*"
---

# General Code Quality

Apply these rules to all code unless a more specific instruction overrides them.

## General rules

- Keep changes minimal, readable, and focused.
- Prefer explicit code over clever code.
- Avoid dead code, commented-out code, and duplicated logic.
- Use meaningful names for variables, functions, types, and modules.
- Prefer small functions with one clear responsibility.
- Prefer early returns when they make logic clearer.
- Avoid deeply nested conditionals.
- Keep files focused. If a file grows too large, suggest splitting it logically.
- Do not silently remove functionality.
- When changing behavior, update or mention related tests, docs, and edge cases.

## Maintainability

- Prefer patterns already used in the project.
- If introducing a new pattern, explain why it is better.
- Avoid premature abstraction.
- Prefer composition over inheritance where appropriate.
- Prefer pure functions for business logic.
- Keep side effects at boundaries: UI events, IPC handlers, network calls, filesystem access, etc.

## Security and robustness

- Validate input from untrusted sources, especially IPC, user input, files, and external APIs.
- Do not log secrets, tokens, passwords, or personal user data.
- Avoid exposing broad filesystem, shell, or process capabilities without clear need.
- Prefer least-privilege permissions in Tauri capabilities.
- Fail safely when input is invalid.

## Comments and documentation

- Prefer self-explanatory code.
- Use comments to explain why, not what.
- Use TODO only when there is a clear follow-up task.
- Document public APIs when their behavior is not obvious.
