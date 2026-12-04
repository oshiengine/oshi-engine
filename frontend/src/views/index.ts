// The views of the settings part and what each one needs.

import type { View } from "../view";
import { activities } from "./activities";
import { avatars } from "./avatars";
import { character } from "./character";
import { contacts } from "./contacts";
import { debug } from "./debug";
import { keys } from "./keys";
import { memory } from "./memory";
import { messages } from "./messages";
import { models } from "./models";
import { modules } from "./modules";
import { overview } from "./overview";
import { places } from "./places";
import { settings } from "./settings";
import { updates } from "./updates";
import { users } from "./users";
import { watcher } from "./watcher";

export interface Page {
  id: string;
  icon: string;
  label: string;
  /** Scope the key needs to see the view. */
  scope?: string;
  admin?: boolean;
  /** Only the owner sees it. */
  owner?: boolean;
  /** In the bottom tab bar on portrait screens; the rest go under "more". */
  primary?: boolean;
  view: View;
}

export const PAGES: Page[] = [
  { id: "overview", icon: "overview", label: "ui-nav-overview", scope: "status:read", primary: true, view: overview },
  { id: "character", icon: "character", label: "ui-nav-character", scope: "character:read", primary: true, view: character },
  { id: "users", icon: "users", label: "ui-nav-users", scope: "users:read", primary: true, view: users },
  { id: "contacts", icon: "heart", label: "ui-nav-contacts", scope: "users:read", view: contacts },
  { id: "activities", icon: "flag", label: "ui-nav-activities", scope: "users:read", view: activities },
  { id: "memory", icon: "memory", label: "ui-nav-memory", scope: "memory:read", primary: true, view: memory },
  { id: "places", icon: "pin", label: "ui-nav-places", scope: "character:read", view: places },
  { id: "avatars", icon: "spark", label: "ui-nav-avatars", scope: "character:read", view: avatars },
  { id: "models", icon: "models", label: "ui-nav-models", scope: "settings:read", view: models },
  { id: "modules", icon: "modules", label: "ui-nav-modules", scope: "modules:read", view: modules },
  { id: "keys", icon: "keys", label: "ui-nav-access", scope: "keys:manage", view: keys },
  { id: "updates", icon: "updates", label: "ui-nav-updates", scope: "system:update", view: updates },
  { id: "messages", icon: "log", label: "ui-nav-messages", admin: true, view: messages },
  { id: "watcher", icon: "watcher", label: "ui-nav-watcher", admin: true, view: watcher },
  { id: "debug", icon: "bug", label: "ui-nav-debug", owner: true, view: debug },
  { id: "settings", icon: "settings", label: "ui-nav-settings", scope: "settings:read", view: settings },
];
