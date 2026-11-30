// The dialogue box: who speaks, her line typed out at the pace of
// `typing_ms`, a notice when she cannot hear, and the input. A tap on the
// line shows the rest at once, or the next queued line.

import { flash, h } from "@shared/dom";
import { t } from "@shared/i18n";
import { icon } from "./icons";
import { Typewriter, lineNodes } from "./text";

interface Queued {
  text: string;
  ms: number;
}

export class Dock {
  readonly el: HTMLElement;
  readonly mapBtn: HTMLButtonElement;
  readonly logBtn: HTMLButtonElement;
  readonly input: HTMLInputElement;
  private plate = h("span.plate");
  private typing = h("span.typing", { hidden: true, "aria-live": "polite" });
  private line = h("p.line", { "aria-live": "polite" });
  private more = h("span.more", { hidden: true }, icon("right"));
  private notice = h("div.notice", { hidden: true, role: "status" });
  private send: HTMLButtonElement;
  private tw: Typewriter;
  private queue: Queued[] = [];
  private advance: number | undefined;
  private herName = "";

  constructor(
    onSpeak: (on: boolean) => void,
    private onSend: (text: string) => Promise<void>,
  ) {
    this.tw = new Typewriter(this.line, onSpeak);
    this.mapBtn = h("button.tool", { type: "button", "aria-pressed": "false", title: t("novel-map"), "aria-label": t("novel-map") }, icon("map")) as HTMLButtonElement;
    this.logBtn = h("button.tool", { type: "button", "aria-pressed": "false", title: t("novel-backlog"), "aria-label": t("novel-backlog") }, icon("backlog")) as HTMLButtonElement;
    this.input = h("input", { type: "text", maxlength: "4000", autocomplete: "off", enterkeyhint: "send", "aria-label": t("novel-say") }) as HTMLInputElement;
    this.send = h("button.send", { type: "submit", title: t("novel-send"), "aria-label": t("novel-send") }, icon("send")) as HTMLButtonElement;
    const form = h("form.say", this.input, this.send);
    form.addEventListener("submit", (e) => {
      e.preventDefault();
      void this.submit();
    });
    this.input.addEventListener("input", () => {
      this.send.disabled = !this.input.value.trim();
    });
    this.send.disabled = true;
    const box = h("div.line-box", { role: "button", tabindex: "0" }, this.line, this.more);
    box.addEventListener("click", () => this.skip());
    box.addEventListener("keydown", (e) => {
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        this.skip();
      }
    });
    this.el = h(
      "section.dock",
      h("div.plate-row", this.plate, this.typing, h("span.grow"), this.mapBtn, this.logBtn),
      box,
      this.notice,
      form,
    );
  }

  setHer(name: string, present: boolean) {
    this.herName = name;
    this.input.placeholder = present ? t("novel-say") : t("novel-say-away", { name });
    this.el.dataset.present = String(present);
    if (!this.plate.textContent && present) this.setPlate("her");
  }

  private setPlate(who: "her" | "you" | null) {
    this.plate.dataset.who = who ?? "";
    this.plate.textContent = who === "her" ? this.herName : who === "you" ? t("novel-you") : "";
  }

  /** The last line of the history, shown at once. */
  showStatic(who: "her" | "you", text: string) {
    this.tw.stop();
    this.setPlate(who);
    this.line.replaceChildren(...lineNodes(text));
    this.line.dataset.who = who;
  }

  /** Her new line: typed out, or queued behind the one being typed. */
  her(text: string, ms: number) {
    this.setTyping(false);
    if (this.tw.typing || this.advance !== undefined) {
      this.queue.push({ text, ms });
      this.more.hidden = false;
      return;
    }
    void this.play({ text, ms });
  }

  private async play(q: Queued) {
    this.setPlate("her");
    this.line.dataset.who = "her";
    this.more.hidden = this.queue.length === 0;
    flash(this.plate, "pop");
    await this.tw.play(q.text, q.ms);
    if (!this.queue.length) return;
    // time to read before the next line comes
    this.advance = window.setTimeout(() => this.next(), Math.min(4000, 1200 + q.text.length * 30));
  }

  private next() {
    clearTimeout(this.advance);
    this.advance = undefined;
    const q = this.queue.shift();
    if (q) void this.play(q);
    else this.more.hidden = true;
  }

  /** Tap on the line: finish it, or go to the next one. */
  skip() {
    if (this.tw.typing) this.tw.finish();
    else if (this.queue.length) this.next();
  }

  setTyping(on: boolean) {
    this.typing.textContent = on ? `${this.herName} …` : "";
    this.typing.hidden = !on;
  }

  setNotice(text: string | null, kind: "away" | "error" = "away") {
    if (!text) {
      this.notice.hidden = true;
      return;
    }
    this.notice.dataset.kind = kind;
    this.notice.replaceChildren(icon(kind === "error" ? "alert" : "hourglass"), h("span", text));
    this.notice.hidden = false;
    flash(this.notice, "rise");
  }

  private async submit() {
    const text = this.input.value.trim();
    if (!text || this.send.dataset.state === "busy") return;
    this.send.dataset.state = "busy";
    try {
      await this.onSend(text);
      this.tw.stop();
      this.queue = [];
      clearTimeout(this.advance);
      this.advance = undefined;
      this.more.hidden = true;
      this.setPlate("you");
      this.line.dataset.who = "you";
      this.line.replaceChildren(...lineNodes(text));
      this.input.value = "";
      this.send.disabled = true;
    } catch {
      flash(this.el, "shake");
    } finally {
      delete this.send.dataset.state;
    }
  }
}
