import { api } from "../api";
import { h, saveButton, toggle } from "../dom";
import { t } from "../i18n";

// API payloads are read loosely; the engine is the source of truth.
type Json = any;

function card(title: string, ...body: (Node | string)[]): HTMLElement {
  return h("section.card", h("h2", title), ...body);
}

function hhmm(iso: string, tz: string): string {
  return new Date(iso).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", timeZone: tz });
}

export async function overview(): Promise<HTMLElement> {
  const [status, life] = await Promise.all([api.get<Json>("/v1/status"), api.get<Json>("/v1/character/life")]);
  const plan = life.plan;
  const day0 = new Date(plan.blocks[0].start).getTime();
  const day1 = new Date(plan.blocks[plan.blocks.length - 1].end).getTime();
  const now = Date.now();
  const timeline = h(
    "div.timeline",
    ...plan.blocks.map((b: Json) => {
      const s = new Date(b.start).getTime();
      const e = new Date(b.end).getTime();
      const el = h("div", {
        title: `${hhmm(b.start, plan.timezone)}–${hhmm(b.end, plan.timezone)} ${b.label}`,
        style: `width:${((e - s) / (day1 - day0)) * 100}%;opacity:${0.15 + 0.85 * b.availability}`,
      });
      if (now >= s && now < e) el.classList.add("now");
      return el;
    }),
  );
  return h(
    "div.grid",
    card(status.character, h("div.big", status.doing), h("div.muted", status.mood)),
    card(
      t("ui-overview-online"),
      ...status.presence.map((p: Json) =>
        h(
          "div.row",
          h("span.dot", { class: p.online ? "on" : "" }),
          h("span.grow", p.platform),
          h("span.muted", hhmm(p.until, plan.timezone)),
        ),
      ),
    ),
    card(
      t("ui-nav-modules"),
      ...(status.modules.length
        ? status.modules.map((m: string) => h("div.row", h("span.dot.on"), m))
        : [h("div.row", h("span.dot"), h("span.muted", "-"))]),
    ),
    h("section.card.wide", h("h2", life.now), timeline),
  );
}

export async function character(): Promise<HTMLElement> {
  const p = await api.get<Json>("/v1/character/personality");
  const area = h("textarea", { spellcheck: "true" }) as HTMLTextAreaElement;
  area.value = p.text;
  const save = saveButton(t("ui-save"), t("ui-saved"), async () => {
    await api.put("/v1/character/personality", { text: area.value });
  });
  area.addEventListener("input", () => {
    delete save.dataset.state;
    save.textContent = t("ui-save");
  });
  return h("div.grid", h("section.card.wide", h("h2", t("ui-character-personality")), area, h("div.row", save)));
}

export async function users(): Promise<HTMLElement> {
  const list = await api.get<Json[]>("/v1/users");
  return h(
    "div.grid",
    ...list.map((e) =>
      card(
        `${e.user.display_name} · ${e.user.role}`,
        ...e.identities.map((i: Json) => h("div.row.mono", `${i.platform}:${i.external_id}`)),
        ...e.features.map(([name, on]: [string, boolean]) =>
          h(
            "div.row",
            h("span.grow", name),
            toggle(on, async (next) => {
              await api.put(`/v1/users/${e.user.id}/features/${name}`, { enabled: next });
            }),
          ),
        ),
      ),
    ),
  );
}

export async function memory(): Promise<HTMLElement> {
  const [short, stances] = await Promise.all([api.get<Json>("/v1/memory/short"), api.get<Json[]>("/v1/stances")]);
  const area = h("textarea") as HTMLTextAreaElement;
  area.value = short.text;
  const save = saveButton(t("ui-save"), t("ui-saved"), async () => {
    await api.put("/v1/memory/short", { text: area.value });
  });
  return h(
    "div.grid",
    h("section.card.wide", h("h2", t("ui-memory-short")), area, h("div.row", save)),
    h(
      "section.card.wide",
      h("h2", t("ui-memory-stances")),
      ...stances.map((s) =>
        h(
          "div.row",
          h("span.big", `${s.stance.score}`),
          h("span.grow", s.stance.statement),
          h("span.dot", { class: s.locked ? "on" : "", title: s.label }),
        ),
      ),
    ),
  );
}

export async function modules(): Promise<HTMLElement> {
  const [mine, store] = await Promise.all([api.get<Json>("/v1/modules"), api.get<Json[]>("/v1/store").catch(() => [])]);
  return h(
    "div.grid",
    card(
      t("ui-nav-modules"),
      ...mine.installed.map((m: Json) =>
        h(
          "div.row",
          h("span.dot", { class: m.connected ? "on" : "" }),
          h("span.grow", `${m.module.installed.id} ${m.module.installed.current}`),
          toggle(m.module.installed.enabled, async (next) => {
            await api.post(`/v1/modules/${m.module.installed.id}/${next ? "enable" : "disable"}`);
          }),
        ),
      ),
    ),
    card(
      t("ui-nav-store"),
      ...store.map((e: Json) =>
        h(
          "div.row",
          h("span.grow", h("div", e.module.name ?? e.module.id), h("div.muted", e.module.description ?? "")),
          e.installed
            ? h("span.muted", t("ui-store-installed"))
            : saveButton(t("ui-store-install"), t("ui-store-installed"), async () => {
                await api.post("/v1/modules/install", { id: e.module.id });
              }),
        ),
      ),
    ),
  );
}

export async function keys(): Promise<HTMLElement> {
  const list = await api.get<Json[]>("/v1/keys");
  return h(
    "div.grid",
    h(
      "section.card.wide",
      h("h2", t("ui-nav-keys")),
      ...list.map((k) =>
        h(
          "div.row",
          h("span.dot", { class: k.revoked_at ? "" : "on" }),
          h("span.grow", k.name),
          h("span.muted", k.level),
          h("span.mono", `oshi_${k.prefix}_…`),
        ),
      ),
    ),
  );
}

export async function watcher(): Promise<HTMLElement> {
  const list = await api.get<Json[]>("/v1/watcher/incidents");
  return h(
    "div.grid",
    h(
      "section.card.wide",
      h("h2", t("ui-nav-watcher")),
      ...list.map((i) =>
        h("div.row", h("span.mono", new Date(i.at).toLocaleString()), h("span", i.incident.kind), h("span.grow.muted", i.incident.detail)),
      ),
    ),
  );
}
