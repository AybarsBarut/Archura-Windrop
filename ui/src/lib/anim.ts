// SPDX-License-Identifier: GPL-2.0-only
// Deterministic motion. Every looping or one-shot animation the views start
// goes through animateTracked (Web Animations API), so the --snapshot harness
// can freeze the whole page at one instant with seekAnimations(ms): each
// animation is paused at currentTime = ms and every registered seek callback
// redraws its frame for that time. Captures are then pixel-stable, and a
// sequence of seeks (motion-send / motion-receive) yields crisp frames.

/** Windows' Fluent "decelerate" curve (FluentEase default). */
export const FLUENT_OUT = 'cubic-bezier(0.1, 0.9, 0.2, 1)';
/** Fluent "accelerate" (Motion.In). */
export const FLUENT_IN = 'cubic-bezier(0.7, 0, 1, 0.5)';
/** The sent check's stroke draw (FluentEase 0.3, 0.6, 0.2, 1). */
export const FLUENT_CHECK = 'cubic-bezier(0.3, 0.6, 0.2, 1)';
/** WPF CubicEase EaseOut. */
export const CUBIC_OUT = 'cubic-bezier(0.215, 0.61, 0.355, 1)';
/** WPF SineEase EaseInOut. */
export const SINE_IN_OUT = 'cubic-bezier(0.37, 0, 0.63, 1)';

export type SeekCallback = (tMs: number) => void;

const tracked = new Set<Animation>();
const seekables = new Set<SeekCallback>();
let currentSeekMs: number | null = null;

/** The frozen snapshot time, or null while time runs. */
export function seekTime(): number | null {
  return currentSeekMs;
}

/**
 * Starts a WAAPI animation and tracks it. While a seek is in force the new
 * animation is paused at the seek time straight away, so content rendered
 * after the seek lands on the same frame as everything else.
 */
export function animateTracked(el: Element, keyframes: Keyframe[], options: KeyframeAnimationOptions): Animation {
  const a = el.animate(keyframes, options);
  tracked.add(a);
  const drop = () => tracked.delete(a);
  a.addEventListener('finish', () => {
    // Infinite animations never finish; finite ones leave the set when done
    // (their final look is the element's static style or fill).
    if (currentSeekMs === null) drop();
  });
  a.addEventListener('cancel', drop);
  if (currentSeekMs !== null) {
    a.pause();
    a.currentTime = currentSeekMs;
  }
  return a;
}

/** Cancels a tracked animation (null-safe). */
export function cancelTracked(a: Animation | null | undefined): void {
  if (!a) return;
  tracked.delete(a);
  a.cancel();
}

/** Registers a redraw-at-time callback; returns an unregister function. */
export function registerSeekable(cb: SeekCallback): () => void {
  seekables.add(cb);
  if (currentSeekMs !== null) cb(currentSeekMs);
  return () => seekables.delete(cb);
}

/**
 * Freezes all motion at `ms`: tracked animations and the document's own
 * (CSS keyframes such as the ask bubble's pop-in, the indeterminate bar) are
 * paused at that time, and every seek callback draws its frame.
 */
export function seekAnimations(ms: number): void {
  currentSeekMs = Math.max(0, ms);
  const all = new Set<Animation>(tracked);
  if (typeof document !== 'undefined' && typeof document.getAnimations === 'function') {
    for (const a of document.getAnimations()) all.add(a);
  }
  for (const a of all) {
    try {
      a.pause();
      a.currentTime = currentSeekMs;
    } catch {
      /* an animation whose effect is gone */
    }
  }
  for (const cb of [...seekables]) {
    try {
      cb(currentSeekMs);
    } catch (err) {
      console.error('[nd] seek callback failed', err);
    }
  }
}

/** Lets time run again: tracked animations resume from where they were frozen. */
export function clearSeek(): void {
  if (currentSeekMs === null) return;
  currentSeekMs = null;
  for (const a of tracked) {
    try {
      if (a.playState === 'paused') a.play();
    } catch {
      /* ignore */
    }
  }
}

declare global {
  interface Window {
    /** Snapshot harness: freeze every animation at `ms`. */
    __ndSeek?: (ms: number) => void;
    /** Snapshot harness: let time run again. */
    __ndClearSeek?: () => void;
  }
}

if (typeof window !== 'undefined') {
  window.__ndSeek ??= seekAnimations;
  window.__ndClearSeek ??= clearSeek;
}
