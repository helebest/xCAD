export interface PointerTelemetryCoalescer<T> {
  schedule(value: T): void;
  flush(): void;
  cancel(): void;
}

/**
 * Leading + trailing `requestAnimationFrame` coalescer for high-frequency pointermove updates.
 * - First sample in a frame applies immediately (0 ms leading-edge latency) and opens a 1-frame guard.
 * - Subsequent sub-frame samples overwrite only the latest pending payload.
 * - Trailing edge flushes the final sub-frame payload on the next animation frame.
 * - `flush()` synchronously commits any pending payload before click/down/mode transitions.
 */
export function createLeadingTrailingRafCoalescer<T>(
  apply: (value: T) => void,
  canApply: () => boolean = () => true,
): PointerTelemetryCoalescer<T> {
  let rafId: number | null = null;
  let pending: T | null = null;
  let hasPending = false;

  function cancel(): void {
    if (
      rafId !== null &&
      typeof window !== 'undefined' &&
      typeof window.cancelAnimationFrame === 'function'
    ) {
      window.cancelAnimationFrame(rafId);
    }
    rafId = null;
    pending = null;
    hasPending = false;
  }

  function schedule(value: T): void {
    if (typeof window === 'undefined' || typeof window.requestAnimationFrame !== 'function') {
      if (canApply()) apply(value);
      return;
    }
    if (rafId === null) {
      if (canApply()) apply(value);
      rafId = window.requestAnimationFrame(() => {
        rafId = null;
        if (!hasPending) return;
        const next = pending as T;
        pending = null;
        hasPending = false;
        if (canApply()) apply(next);
      });
    } else {
      pending = value;
      hasPending = true;
    }
  }

  function flush(): void {
    const shouldApply = hasPending;
    const next = pending as T;
    cancel();
    if (shouldApply && canApply()) {
      apply(next);
    }
  }

  return { schedule, flush, cancel };
}
