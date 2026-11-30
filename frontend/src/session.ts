// Who is signed in and what the key may do.

import { api } from "./api";

export interface Me {
  key_id: string;
  name: string;
  level: string;
  scopes: string[];
  user_id: string | null;
  expires_at: string | null;
  session: boolean;
  login: { id: string; username: string } | null;
  user: { id: string; display_name: string; role: string } | null;
}

export interface UiPart {
  id: string;
  module: string;
  route: string;
  url: string;
  standalone: boolean;
  own_domain: boolean;
}

export interface UiInfo {
  version: string;
  serve_ui: boolean;
  public_url: string | null;
  parts: UiPart[];
}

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
