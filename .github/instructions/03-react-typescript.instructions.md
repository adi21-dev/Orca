---
applyTo: "**/*.{ts,tsx,js,jsx}"
---

# React and TypeScript Best Practices

## TypeScript rules

- Prefer strict TypeScript.
- Avoid `any`. Use `unknown` and narrow the type when the input is uncertain.
- Prefer explicit types for function parameters and return types in shared utilities.
- Prefer discriminated unions over optional boolean flags when modeling state.
- Prefer readonly types where mutation is not intended.
- Avoid non-null assertions unless the value is guaranteed by earlier validation.
- Use type guards and runtime validation at boundaries: IPC, localStorage, network, user input.
- Prefer simple, serializable data structures.

## React rules

- Prefer function components and hooks.
- Keep components focused.
- Separate presentation components from data-fetching and side-effect logic.
- Keep render logic simple.
- Avoid heavy computation inside render.
- Avoid side effects in render.
- Use effects only for synchronization with external systems, subscriptions, or lifecycle-like behavior.
- Always consider cleanup for subscriptions, timers, abort controllers, and event listeners.
- Prefer controlled inputs unless there is a strong reason not to.
- Handle loading, error, empty, and pending states explicitly.

## State management

- Prefer local component state for UI-only state.
- Prefer lifted state only when multiple components need it.
- Prefer context for low-frequency global UI state.
- Use a state management library only when complexity justifies it.
- Avoid prop drilling through many layers.
- Keep server/native-app state and UI state separate where possible.

## Performance and UX

- Avoid premature memoization.
- Use `useMemo`, `useCallback`, and `React.memo` only when there is a measured or likely performance problem.
- Avoid passing new objects, arrays, or inline functions into expensive child components unless needed.
- Prefer pagination or virtualization for large lists.
- Keep forms responsive.
- Provide user feedback for async operations: loading, success, error.

## Accessibility

- Use semantic HTML elements.
- Use real buttons for actions.
- Use labels for form fields.
- Preserve keyboard navigation.
- Do not remove focus outlines without providing an accessible alternative.
