// The settings part's event stream: one shared connection, with listeners
// per event type for the views.

import { Stream } from "@shared/events";
import type { EngineEvent } from "@shared/types";

type Listener = (e: EngineEvent) => void;
const listeners = new Map<string, Set<Listener>>();
const stateListeners = new Set<(live: boolean) => void>();
let stream: Stream | null = null;
let live = false;

function setLive(v: boolean) {
  live = v;
  for (const fn of stateListeners) fn(v);
}

export function startEvents() {
  if (stream) return;
  stream = new Stream({
    mine: false,
    onEvent: (ev) => {
      for (const fn of listeners.get(ev.type) ?? []) fn(ev);
      for (const fn of listeners.get("*") ?? []) fn(ev);
    },
    onStale: () => undefined,
    onLive: setLive,
  });
}

export function stopEvents() {
  const s = stream;
  stream = null;
  if (s) s.stop();
  else setLive(false);
}

/** Subscribes to one event type ("*" for all). Returns the unsubscribe. */
export function onEvent(type: string, fn: Listener): () => void {
  let set = listeners.get(type);
  if (!set) listeners.set(type, (set = new Set()));
  set.add(fn);
  return () => set.delete(fn);
}

export function onLive(fn: (live: boolean) => void): () => void {
  stateListeners.add(fn);
  fn(live);
  return () => stateListeners.delete(fn);
}
