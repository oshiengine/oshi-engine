// Overview: how she is, where she is online, what she is about to do.

import { api } from "@shared/api";
import { fill, flash, h } from "@shared/dom";
import { fmtTime, t } from "@shared/i18n";
import { avatar, badge, card, chip, dot, empty, moduleProblemText } from "../components/controls";
import { bar, dominantEmotion, emotionBars, moodFace } from "../components/meters";
import { type PlatformState, applyEvent, avatarDot, best, lastSeen, platformMark, stateLabel } from "../components/people";
import { ago, countdown, now, setServerNow } from "../components/time";
import { type Act, guestChips, partsBar } from "../components/activity";
import { type Plan, agenda, blockAt, timeline } from "../components/timeline";
import { icon } from "../icons";
import { can, levelAtLeast } from "../session";
import { type ViewCtx, viewHead } from "../view";

type Json = any;

const JOB_ICON: Record<string, string> = { reply: "message", initiative: "spark", goodbye: "wave", check_back: "hourglass" };

function jobRow(j: Json, tz: string, running = false): HTMLElement {
  const who = j.user_name ?? j.chat_title ?? t("ui-queue-someone");
  const what = j.kind === "initiative" && j.reason ? t(`ui-queue-reason-${j.reason}`) : t(`ui-queue-kind-${j.kind}`);
  let when: HTMLElement;
  if (running) when = badge(t("ui-queue-running"), "accent", "play");
  else if (j.ready) when = badge(t("ui-queue-ready"), "ok", "check");
  else if (j.waiting_for_presence)
    when = h("span.q-when.wait", { title: t("ui-queue-waiting-presence") }, icon("offline"), countdown(j.not_before));
  else when = h("span.q-when", { title: fmtTime(j.not_before, tz) }, icon("clock"), countdown(j.not_before));
  return h(
    `div.q-row.kind-${j.kind}${running ? ".running" : ""}`,
    h("span.q-ic", icon(JOB_ICON[j.kind] ?? "message")),
    h("span.q-main", h("b", who), h("span.muted", what)),
    j.platform ? chip(j.platform, { icon: "chat" }) : null,
    h("span.q-prio", { title: t("ui-queue-priority") }, bar(Math.max(0, Math.min(1, (j.priority + 1) / 3)))),
    when,
  );
}

export async function overview(ctx: ViewCtx): Promise<HTMLElement> {
  const actsOk = can("users:read");
  const [status, emotion, life] = await Promise.all([
    api.get<Json>("/v1/status"),
    api.get<Json>("/v1/character/emotion"),
    api.get<{ plan: Plan; now: string; activities?: Act[] }>("/v1/character/life"),
  ]);
  setServerNow(status.now);
  let plan = life.plan;
  let acts: Act[] = life.activities ?? [];
  const tz = plan.timezone;
  const actHref = actsOk ? "#activities" : undefined;

  // mood
  const faceHost = h("div.face-host");
  const emoHost = h("div.emo-host");
  const paintMood = (e: Json) => {
    const dom = dominantEmotion(e.state.levels);
    fill(faceHost, moodFace(e.pad, e.state.energy, dom, 112));
    fill(emoHost, emotionBars(e.state.levels, e.state.energy));
    faceHost.title = dom ? t(`ui-emotion-${dom}`) : "";
  };
  paintMood(emotion);

  // activity now
  const actHost = h("div.act-now");
  const paintActivity = () => {
    const b = blockAt(plan, now());
    const i = b ? plan.blocks.indexOf(b) : -1;
    const a = b?.planned ? acts.find((x) => x.id === b.planned?.id) : undefined;
    // the next block that is not part of the same activity
    const next = plan.blocks.slice(i + 1).find((x) => !a || x.planned?.id !== a.id);
    const nextAct = next?.planned ? acts.find((x) => x.id === next.planned?.id) : undefined;
    let cur: HTMLElement;
    if (a) {
      cur = h(
        "div.act-cur-wrap",
        h(
          actHref ? "a.act-cur.act-" + a.kind : "div.act-cur.act-" + a.kind,
          { href: actHref },
          h("span.act-ic", icon(a.kind)),
          h("div", h("div.big", a.summary), h("div.muted", `${b!.label === a.title ? t(`ui-activity-${a.kind}`) : b!.label} · ${fmtTime(a.start, tz)}–${fmtTime(a.end, tz)}`)),
          h("span.grow"),
          countdown(a.end, { total: new Date(a.end).getTime() - new Date(a.start).getTime() }),
        ),
        partsBar(a, tz),
        guestChips(a),
      );
    } else if (b) {
      cur = h(
        `div.act-cur.act-${b.activity}`,
        h("span.act-ic", icon(b.activity)),
        h("div", h("div.big", b.label), h("div.muted", `${t(`ui-activity-${b.activity}`)} · ${fmtTime(b.start, tz)}–${fmtTime(b.end, tz)}`)),
        h("span.grow"),
        countdown(b.end, { total: new Date(b.end).getTime() - new Date(b.start).getTime() }),
      );
    } else cur = h("div.big", status.doing);
    fill(
      actHost,
      cur,
      next
        ? h(
            "div.act-next",
            icon("right"),
            h("span.muted", t("ui-overview-next")),
            nextAct ? icon(nextAct.event ? "star" : "flag") : icon(next.activity),
            h("span", nextAct ? nextAct.summary : next.label),
            h("span.muted", fmtTime(next.start, tz)),
          )
        : null,
    );
  };
  paintActivity();

  // presence
  const presHost = h("div.pres-list");
  const paintPresence = (list: Json[]) => {
    fill(
      presHost,
      list.length
        ? list.map((p) =>
            h(
              `div.pres-row${p.online ? ".on" : ""}`,
              dot(p.online ? "ok" : "off", p.online ? t("ui-overview-online") : t("ui-overview-offline")),
              h("span.pres-p", icon(p.platform === "terminal" ? "terminal" : "chat"), h("b", p.platform)),
              h("span.muted.grow", p.activity_label ?? ""),
              p.until
                ? h(
                    "span.pres-until",
                    { title: `${p.online ? t("ui-overview-online-until") : t("ui-overview-back-at")} ${fmtTime(p.until, tz)}` },
                    icon(p.online ? "online" : "offline"),
                    // presence that lasts days is "always online"
                    new Date(p.until).getTime() - now() > 86400000 ? h("span", "∞") : countdown(p.until),
                  )
                : null,
            ),
          )
        : empty(t("ui-overview-no-platforms"), "offline"),
    );
  };
  paintPresence(status.presence ?? []);

  // modules connected, and the ones whose service refuses them
  const modHost = h("div.mod-dots");
  const failHost = h("div.mod-fails");
  let failingNow: string | null = null;
  const paintModules = (s: Json) => {
    const failing: Json[] = s.failing_modules ?? [];
    const bad = new Set(failing.map((p) => p.module_id));
    const ok = ((s.modules ?? []) as string[]).filter((m) => !bad.has(m));
    fill(
      modHost,
      ok.length || failing.length
        ? [...failing.map((p) => chip(p.module_id, { icon: "alert", cls: "fail", title: moduleProblemText(p) })), ...ok.map((m) => chip(m, { icon: "box", cls: "on" }))]
        : h("span.muted", t("ui-overview-no-modules")),
    );
    fill(
      failHost,
      failing.map((p) =>
        h("a.mod-fail", { href: `#modules/${encodeURIComponent(p.module_id)}`, title: p.detail ?? "" }, icon("alert"), h("span.grow", h("b", p.module_id), " ", moduleProblemText(p)), ago(p.since)),
      ),
    );
    // Show where it changed when a module starts or stops failing.
    const key = failing.map((p) => `${p.module_id}:${p.reason}`).join(",");
    if (failingNow !== null && key !== failingNow) flash(modHost, key ? "shake" : "restored");
    failingNow = key;
  };
  paintModules(status);

  // queue
  const queueHost = h("div.q-list");
  const queueCount = h("span.count");
  const paintQueue = (q: Json) => {
    setServerNow(q.now);
    const rows = [q.running ? jobRow(q.running, tz, true) : null, ...q.pending.map((j: Json) => jobRow(j, tz))].filter(Boolean) as HTMLElement[];
    queueCount.textContent = String(q.pending.length + (q.running ? 1 : 0));
    fill(queueHost, rows.length ? rows : empty(t("ui-queue-empty"), "check"));
  };
  if (can("status:read")) paintQueue(await api.get<Json>("/v1/queue"));

  // the people she talks with: who is around now, then who was last
  let peopleHost: HTMLElement | null = null;
  let people: Json[] = [];
  const paintPeople = () => {
    if (!peopleHost) return;
    const rank = { online: 0, idle: 1, offline: 2 };
    const rows = people
      .filter((e) => e.user.enabled && (e.presence ?? []).length)
      .sort((a, b) => rank[best(a.presence)] - rank[best(b.presence)] || (lastSeen(b.presence) ?? "").localeCompare(lastSeen(a.presence) ?? ""))
      .slice(0, 8);
    fill(
      peopleHost,
      rows.length
        ? rows.map((e) => {
            const pres = e.presence as PlatformState[];
            const s = best(pres);
            const seen = lastSeen(pres);
            return h(
              `a.ppl-mini.st-${s}`,
              { href: `#users/${e.user.id}`, "data-id": e.user.id },
              h("span.av-wrap", avatar(e.user.display_name, e.user.id), avatarDot(pres)),
              h("span.grow.ppl-name", h("b", e.user.display_name), h("span.muted", s === "offline" && seen ? [t("ui-people-last-seen"), " ", ago(seen)] : stateLabel(s))),
              h("span.ppl-pfs", ...pres.map((p) => platformMark(p.platform, p))),
            );
          })
        : empty(t("ui-overview-people-none"), "users"),
    );
  };
  if (can("users:read")) {
    peopleHost = h("div.ppl-list");
    people = await api.get<Json[]>("/v1/users").catch(() => [] as Json[]);
    paintPeople();
  }

  // timeline
  const tlHost = h("div.tl-host");
  const paintTimeline = () => fill(tlHost, timeline(plan, { actHref }), agenda(plan, { actHref }));
  paintTimeline();

  // recent incidents for admins
  let incHost: HTMLElement | null = null;
  const paintIncidents = async () => {
    if (!incHost) return;
    const list = (await api.get<Json[]>("/v1/watcher/incidents?limit=200").catch(() => [] as Json[]))
      .sort((a, b) => new Date(b.at).getTime() - new Date(a.at).getTime())
      .slice(0, 4);
    fill(
      incHost,
      list.length
        ? list.map((i) =>
            h(`a.inc-mini.k-${i.incident.kind}`, { href: "#watcher" }, icon(i.incident.kind), h("span.grow", t(`ui-incident-${i.incident.kind.replace(/_/g, "-")}`)), ago(i.at)),
          )
        : empty(t("ui-watcher-none"), "shield"),
    );
  };
  if (levelAtLeast("admin")) {
    incHost = h("div.inc-list");
    await paintIncidents();
  }

  // live updates
  ctx.on("emotion_changed", async () => {
    const e = await api.get<Json>("/v1/character/emotion");
    paintMood(e);
    flash(faceHost, "pop");
  });
  ctx.on("presence", async () => {
    paintPresence(await api.get<Json[]>("/v1/character/presence"));
    flash(presHost, "restored");
  });
  ctx.on("module_status", async () => {
    paintModules(await api.get<Json>("/v1/status"));
  });
  ctx.on("watcher_incident", () => paintIncidents());
  ctx.on("user_presence", (ev) => {
    const e = people.find((x) => x.user.id === ev.user_id);
    if (!e) return;
    e.presence = applyEvent(e.presence ?? [], ev as unknown as PlatformState);
    paintPeople();
    const row = peopleHost?.querySelector(`.ppl-mini[data-id="${e.user.id}"]`);
    if (row) flash(row as HTMLElement, "pop");
  });
  ctx.every(4000, async () => {
    if (can("status:read")) paintQueue(await api.get<Json>("/v1/queue").catch(() => ({ now: new Date().toISOString(), pending: [], running: null })));
  });
  // her day changes when an activity is planned, moved or ends
  const reloadLife = async () => {
    const l = await api.get<{ plan: Plan; activities?: Act[] }>("/v1/character/life");
    plan = l.plan;
    acts = l.activities ?? [];
    paintTimeline();
    paintActivity();
    flash(actHost, "restored");
  };
  ctx.on("activity_changed", (ev) => {
    if (ev.change !== "step") reloadLife();
    else paintActivity();
  });
  let lastBlock = blockAt(plan, now());
  ctx.every(15000, async () => {
    const b = blockAt(plan, now());
    if (!b) {
      const l = await api.get<{ plan: Plan; activities?: Act[] }>("/v1/character/life");
      plan = l.plan;
      acts = l.activities ?? [];
      paintTimeline();
    }
    if (b !== lastBlock) {
      lastBlock = b;
      paintActivity();
    }
  });

  const root = h(
    "div.view.overview",
    viewHead(status.character, "overview", status.busy ? badge(t("ui-overview-busy"), "accent", "message") : null),
    h(
      "div.ov-grid",
      card(t("ui-overview-mood"), { icon: "heart", cls: "ov-mood" }, h("div.mood-wrap", faceHost, emoHost)),
      card(t("ui-overview-doing"), { icon: "clock", cls: "ov-act" }, actHost),
      card(t("ui-overview-presence"), { icon: "online", cls: "ov-pres" }, presHost, h("div.sub-h", icon("box"), t("ui-nav-modules")), modHost, failHost),
      peopleHost ? card(t("ui-overview-people"), { icon: "users", cls: "ov-people", actions: [h("a.btn.quiet", { href: "#users", title: t("ui-nav-users") }, icon("right"))] }, peopleHost) : null,
      card(t("ui-overview-queue"), { icon: "message", cls: "ov-queue", actions: [queueCount] }, queueHost),
      incHost ? card(t("ui-nav-watcher"), { icon: "watcher", cls: "ov-inc", actions: [h("a.btn.quiet", { href: "#watcher" }, icon("right"))] }, incHost) : null,
      card(t("ui-overview-day"), { icon: "calendar", cls: "ov-day", actions: [h("a.btn.quiet", { href: "#character/day", title: t("ui-character-day") }, icon("right"))] }, tlHost),
    ),
  );
  return root;
}
