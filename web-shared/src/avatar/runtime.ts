// Runtime scripts the owner installed (Cubism Core, Spine builds), loaded
// with script tags from the engine. Every Spine build defines a global
// `spine`; each one is captured right after it loads and the global is
// cleared, so several versions can live on one page.

import type { RuntimeScript } from "./types";

declare global {
  interface Window {
    Live2DCubismCore?: unknown;
    spine?: unknown;
  }
}

// A spine-webgl build: the classes differ between versions, so only the
// renderer touches them.
export type SpineNS = any;

const loaded = new Map<string, Promise<unknown>>();

function script(url: string): Promise<void> {
  return new Promise<void>((resolve, reject) => {
    const s = document.createElement("script");
    s.src = url;
    s.onload = () => resolve();
    s.onerror = () => {
      s.remove();
      reject(new Error(`${url} did not load`));
    };
    document.head.append(s);
  });
}

// Spine scripts load one after another, so a capture never sees another
// version's global.
let queue: Promise<unknown> = Promise.resolve();

function once<T>(id: string, load: () => Promise<T>): Promise<T> {
  let p = loaded.get(id) as Promise<T> | undefined;
  if (!p) {
    p = load();
    loaded.set(id, p);
    p.catch(() => loaded.delete(id));
  }
  return p;
}

export function loadCubismCore(url: string): Promise<void> {
  if (window.Live2DCubismCore) return Promise.resolve();
  return once("cubism-core", () => script(url));
}

/** The Cubism 2 runtime (`live2d.min.js`), which defines `window.Live2D`. */
export function loadCubism2(url: string): Promise<void> {
  if ((window as unknown as { Live2D?: unknown }).Live2D) return Promise.resolve();
  return once("cubism2", () => script(url));
}

/** The `spine` namespace of one version. */
export function loadSpine(version: string, url: string): Promise<SpineNS> {
  return once(`spine-${version}`, () => {
    const run = queue.then(async () => {
      window.spine = undefined;
      await script(url);
      const ns = window.spine;
      window.spine = undefined;
      if (!ns) throw new Error(`Spine ${version} defined nothing`);
      return ns;
    });
    queue = run.catch(() => undefined);
    return run;
  });
}

/** Loads what `scripts` lists; Spine namespaces by version. */
export async function loadRuntimes(scripts: RuntimeScript[]): Promise<Map<string, SpineNS>> {
  const spines = new Map<string, SpineNS>();
  for (const s of scripts) {
    if (s.id === "cubism-core") await loadCubismCore(s.url);
    else if (s.id === "cubism2") await loadCubism2(s.url);
    else if (s.id.startsWith("spine-") && s.version) spines.set(s.version, await loadSpine(s.version, s.url));
  }
  return spines;
}
