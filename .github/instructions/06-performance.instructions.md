---
applyTo: "**/*"
---

# Performance Checklist

Prefer correctness and maintainability first. Optimize when there is a clear reason.

## General performance

- Measure before optimizing.
- Avoid premature optimization.
- Reduce unnecessary work.
- Avoid repeated computation in loops.
- Avoid unnecessary allocations.
- Prefer batch operations when appropriate.
- Avoid blocking the UI thread.

## React performance

- Avoid unnecessary re-renders.
- Keep component renders cheap.
- Avoid large inline objects or arrays passed to expensive child components.
- Use memoization only when there is a clear benefit.
- Use pagination or virtualization for long lists.
- Lazy-load heavy components or routes when appropriate.
- Avoid excessive context updates.
- Keep form state updates efficient.

## Rust performance

- Avoid needless cloning.
- Prefer borrowing when ownership is not needed.
- Prefer iterators where they are clear and efficient.
- Avoid blocking async tasks.
- Use background threads or async tasks for heavy CPU work.
- Prefer efficient data structures.
- Avoid repeated filesystem access when caching is safe and appropriate.

## Tauri performance

- Keep IPC payloads small.
- Serialize only the fields the frontend needs.
- Avoid sending large binary data through JSON IPC unless necessary.
- Prefer streaming or chunking for large data.
- Move heavy processing out of command handlers when it would block responsiveness.
- Use events for progress updates instead of repeatedly polling.
