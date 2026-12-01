// The scene: a full-bleed background (or a gradient by kind) that
// crossfades on a change, and her: the Live2D canvas, a placeholder card,
// or a small marker of where she is when she is elsewhere.

import { fill, h, reducedMotion } from "@shared/dom";
import { serverNow } from "@shared/clock";
import { t } from "@shared/i18n";
import { icon, kindIcon } from "./icons";
import { moodFace } from "./mood";
import type { Her, NovelView, PickerScene, SceneKind, TripView } from "./types";

const FADE = 250;

/** Media id inside a signed background URL; the token changes every few hours. */
function mediaKey(url: string): string {
  return url.split("/").pop()?.split(".")[0] ?? url;
}

function preload(url: string): Promise<boolean> {
  const img = new Image();
  img.src = url;
  return img.decode().then(
    () => true,
    () => false,
  );
}

/** A background layer: an image, or the gradient of its kind. */
export function backdrop(url: string | null, kind: SceneKind, night: boolean): HTMLElement {
  const el = h("div.bg", { "data-kind": kind, "data-night": String(night) });
  if (url) el.style.backgroundImage = `url("${url}")`;
  return el;
}

export class Stage {
  readonly el: HTMLElement;
  readonly l2dHost: HTMLElement;
  private layer: HTMLElement | null = null;
  private key = "";
  private veil = h("div.veil");
  private card: HTMLElement;
  private cardName = h("span.her-name");
  private cardMood = h("span.her-mood");
  private away: HTMLElement;
  private her = h("div.her", { "data-show": "none" });
  private present = false;
  private ready = false;
  private seq = 0;
  private trip = h("div.trip", { hidden: true });
  private tripKey = "";
  private tripTimer = 0;

  constructor(
    private onWalk: (scene: string) => void,
    private onArrive: () => void,
  ) {
    // The canvas host keeps its size while hidden, so the renderer can
    // load before she fades in.
    this.l2dHost = h("div.l2d");
    this.card = h("div.her-card", h("div.silhouette", silhouette()), h("div.her-tag", this.cardName, this.cardMood));
    this.away = h("div.away");
    this.her.append(this.l2dHost, this.card, h("span.sleep-badge", icon("sleep")), this.away);
    this.el = h("div.stage", h("div.scene", this.veil), this.her, this.trip);
  }

  /** Draws `v`. `animate` crossfades what changed. */
  render(v: NovelView, name: string, live2dReady: boolean, animate: boolean) {
    const scene = v.scene;
    const kind = scene?.kind ?? "other";
    const nightImage = Boolean(v.night && scene?.background_night_url);
    this.setBackground(v.background_url, kind, v.night, animate);
    // a day image at night gets a dark veil
    this.el.dataset.veil = String(v.night && Boolean(v.background_url) && !nightImage);
    this.renderHer(v.her, v.scenes, name, live2dReady);
    this.renderTrip(v.trip, name);
  }

  /** On the way: the place ahead is blurred, and a card counts down. */
  private renderTrip(trip: TripView | null, name: string) {
    this.el.dataset.travel = String(Boolean(trip));
    const key = trip ? `${trip.to}|${trip.arrive_at}` : "";
    if (key === this.tripKey) return;
    this.tripKey = key;
    clearInterval(this.tripTimer);
    if (!trip) {
      this.trip.hidden = true;
      return;
    }
    const start = Date.parse(trip.depart_at);
    const end = Date.parse(trip.arrive_at);
    const left = h("span.trip-left");
    const bar = h("span.trip-fill");
    const tick = () => {
      const now = serverNow();
      const done = Math.min(1, Math.max(0, (now - start) / Math.max(1, end - start)));
      bar.style.width = `${done * 100}%`;
      left.textContent = t("novel-trip-left", { n: Math.max(1, Math.ceil((end - now) / 60000)) });
      if (now >= end) {
        clearInterval(this.tripTimer);
        this.onArrive();
      }
    };
    fill(
      this.trip,
      h("span.trip-ic", icon(trip.mode)),
      h(
        "span.trip-t",
        h("b", t("novel-trip-to", { place: trip.to_name })),
        h("small", t(`ui-travel-mode-${trip.mode}`), trip.together ? ` · ${t("novel-trip-with", { name })}` : "", " · ", left),
        h("span.trip-bar", bar),
      ),
    );
    this.trip.hidden = false;
    tick();
    this.tripTimer = window.setInterval(tick, 1000);
  }

  private async setBackground(url: string | null, kind: SceneKind, night: boolean, animate: boolean) {
    const key = url ? `u:${mediaKey(url)}` : `k:${kind}:${night}`;
    if (key === this.key) return;
    this.key = key;
    const seq = ++this.seq;
    if (url && !(await preload(url))) url = null;
    if (seq !== this.seq) return;
    const next = backdrop(url, kind, night);
    const old = this.layer;
    this.layer = next;
    this.veil.before(next);
    if (!old) return;
    if (!animate || reducedMotion()) return old.remove();
    next.animate([{ opacity: 0 }, { opacity: 1 }], { duration: FADE, easing: "ease-out" }).finished.then(
      () => old.remove(),
      () => old.remove(),
    );
  }

  private renderHer(her: Her, scenes: PickerScene[], name: string, live2dReady: boolean) {
    this.present = her.present;
    this.ready = live2dReady;
    this.el.dataset.asleep = String(her.present && her.asleep);
    this.cardName.textContent = name;
    this.cardMood.replaceChildren(moodFace(her.mood, 22));
    this.cardMood.title = her.mood.dominant ? t(`ui-emotion-${her.mood.dominant}`) : "";
    this.fillAway(her, scenes, name);
    this.show();
  }

  /** One of model, placeholder or marker; CSS crossfades between them. */
  private show() {
    this.her.dataset.show = !this.present ? "away" : this.ready ? "live2d" : "card";
  }

  /** Swaps the placeholder for the model once it is loaded, or back. */
  live2d(ready: boolean) {
    this.ready = ready;
    this.show();
  }

  private awayKey = "";

  /** The marker; a button that walks there when her scene is open to the user. */
  private fillAway(her: Her, scenes: PickerScene[], name: string) {
    // her scene is in the picker only when the user may go there
    const target = her.scene_id && !her.asleep ? scenes.find((s) => s.id === her.scene_id && !s.here) : undefined;
    const where = her.scene_name ?? t("novel-away");
    const key = [target?.id, her.scene_id, her.asleep, where, her.activity, name].join("|");
    if (key === this.awayKey) return;
    this.awayKey = key;
    const scene = her.scene_id ? scenes.find((s) => s.id === her.scene_id) : undefined;
    const ic = her.asleep ? icon("sleep") : her.scene_id ? kindIcon(scene?.kind ?? "other") : icon("away");
    const body = [
      h("span.away-ic", ic),
      h("span.away-t", h("b", her.asleep ? t("novel-asleep-at", { name, place: where }) : t("novel-her-at", { name, place: where })), h("small", her.activity)),
    ];
    let next: HTMLElement;
    if (target) {
      next = h("button.away", { type: "button", title: t("novel-walk", { place: target.name }) }, ...body, h("span.away-go", icon("walk"), icon("right")));
      next.addEventListener("click", () => {
        next.dataset.state = "busy";
        this.onWalk(target.id);
      });
    } else next = h("div.away", ...body);
    this.away.replaceWith(next);
    this.away = next;
  }

  /** Puts the walk button back after a failed move. */
  resetAway() {
    delete this.away.dataset.state;
  }

  /** Where her card and marker sit: the centre of the free stage. */
  setCentre(cx: number) {
    this.el.style.setProperty("--cx", `${cx * 100}%`);
  }
}

function silhouette(): SVGSVGElement {
  const NS = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(NS, "svg");
  svg.setAttribute("viewBox", "0 0 200 300");
  svg.setAttribute("aria-hidden", "true");
  svg.innerHTML =
    '<defs><linearGradient id="sil" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#fff" stop-opacity=".55"/><stop offset="1" stop-color="#fff" stop-opacity=".08"/></linearGradient></defs>' +
    '<path fill="url(#sil)" d="M100 22c-26 0-44 21-44 49 0 18 7 33 18 42-30 9-52 33-58 68l-6 119h180l-6-119c-6-35-28-59-58-68 11-9 18-24 18-42 0-28-18-49-44-49z"/>';
  return svg;
}
