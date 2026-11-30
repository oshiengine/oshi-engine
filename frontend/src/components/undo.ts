// Delete with undo: the row turns into an undo bar in the same spot, and
// the request goes out only when the bar runs out.

import { collapse, expand, flash, h, reducedMotion } from "@shared/dom";
import { t } from "@shared/i18n";
import { icon } from "../icons";
import { errorLine } from "./controls";

const UNDO_MS = 5000;

interface Pending {
  fire: (keepalive: boolean) => void;
}
const pending = new Set<Pending>();

/** Sends every waiting delete now, e.g. when leaving the view. */
export function flushPending(keepalive = false) {
  for (const p of [...pending]) p.fire(keepalive);
}

addEventListener("pagehide", () => flushPending(true));

export interface UndoOpts {
  commit: (o: { keepalive: boolean }) => Promise<unknown>;
  label?: string;
  ms?: number;
  /** After the server confirmed. */
  onCommitted?: () => void;
  onRestored?: () => void;
}

export function undoable(row: HTMLElement, opts: UndoOpts) {
  const ms = opts.ms ?? UNDO_MS;
  const undoBtn = h("button.btn.ghost.undo-btn", { type: "button" }, icon("undo"), h("span", t("ui-undo")));
  const secs = h("span.undo-secs");
  const bar = h(
    "div.undo-bar",
    { role: "status", style: { "--undo-ms": `${ms}ms` } },
    icon("trash"),
    h("span.undo-label", opts.label ?? t("ui-deleted")),
    secs,
    undoBtn,
    h("span.undo-strip"),
  );
  const height = row.getBoundingClientRect().height;
  bar.style.minHeight = `${Math.min(height, 56)}px`;
  row.replaceWith(bar);
  if (!reducedMotion()) bar.animate([{ opacity: 0.4 }, { opacity: 1 }], { duration: 160 });

  const started = Date.now();
  const secTimer = window.setInterval(() => {
    secs.textContent = String(Math.max(0, Math.ceil((ms - (Date.now() - started)) / 1000)));
  }, 250);
  secs.textContent = String(Math.ceil(ms / 1000));

  let settled = false;
  const entry: Pending = {
    fire: (keepalive) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      clearInterval(secTimer);
      pending.delete(entry);
      bar.dataset.state = "busy";
      opts.commit({ keepalive }).then(
        async () => {
          await collapse(bar);
          bar.remove();
          opts.onCommitted?.();
        },
        (e) => {
          if (!bar.isConnected) return;
          bar.replaceWith(row);
          row.append(errorLine(e));
          flash(row, "shake");
        },
      );
    },
  };
  const timer = window.setTimeout(() => entry.fire(false), ms);
  pending.add(entry);

  undoBtn.addEventListener("click", () => {
    if (settled) return;
    settled = true;
    clearTimeout(timer);
    clearInterval(secTimer);
    pending.delete(entry);
    bar.replaceWith(row);
    expand(row, 180);
    flash(row, "restored");
    opts.onRestored?.();
  });
}
