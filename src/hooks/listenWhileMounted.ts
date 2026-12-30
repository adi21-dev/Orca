/**
 * Starts an event subscription and removes it on cleanup, including when it
 * resolves after the component has already unmounted.
 */
export function listenWhileMounted(
  start: () => Promise<() => void>,
  onError?: (err: unknown) => void,
): () => void {
  let active = true;
  let unlisten: (() => void) | undefined;
  start()
    .then((stop) => {
      if (active) unlisten = stop;
      else stop();
    })
    .catch((err: unknown) => {
      if (active) onError?.(err);
    });
  return () => {
    active = false;
    unlisten?.();
  };
}
