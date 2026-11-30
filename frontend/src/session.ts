// Who is signed in and what the key may do.

import { api } from "@shared/api";
import type { Me, UiInfo } from "@shared/types";

export let me: Me | null = null;
export let ui: UiInfo | null = null;

export async function loadMe(): Promise<Me> {
  me = await api.get<Me>("/v1/auth/me");
  return me;
}

export async function loadUi(): Promise<UiInfo | null> {
  ui = await api.publicGet<UiInfo>("/v1/ui").catch(() => null);
  return ui;
}

export function clearMe() {
  me = null;
}

export function can(scope: string): boolean {
  return Boolean(me?.scopes.includes(scope));
}

const LEVELS = ["viewer", "user", "module", "admin", "owner"];

export function levelAtLeast(level: string): boolean {
  return LEVELS.indexOf(me?.level ?? "") >= LEVELS.indexOf(level);
}

export function levelsUpToMine(): string[] {
  const mine = LEVELS.indexOf(me?.level ?? "viewer");
  return LEVELS.filter((l, i) => i <= mine && l !== "module");
}
