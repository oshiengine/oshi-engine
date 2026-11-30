// The composer at the bottom: text, a photo to stage with a caption, the
// sticker panel and the voice recorder. Photo, sticker and voice buttons
// exist only when an extension turns them on. The main button is the mic
// while the field is empty and voice is on, otherwise send.

import { flash, h, reducedMotion } from "@shared/dom";
import { t } from "@shared/i18n";
import { fmtDuration } from "./bubbles";
import { allows, stickerList } from "./ext";
import { icon } from "./icons";

export interface ComposerHooks {
  text(text: string): void;
  photo(file: File, caption: string): void;
  sticker(emoji: string): void;
  voice(blob: Blob, secs: number, mime: string): void;
}

const MAX_RECORD_S = 300;
const CANCEL_DX = 110;

function pickMime(): string {
  const options = ["audio/ogg;codecs=opus", "audio/webm;codecs=opus", "audio/webm", "audio/mp4"];
  if (typeof MediaRecorder === "undefined") return "";
  return options.find((m) => MediaRecorder.isTypeSupported(m)) ?? "";
}

function finePointer(): boolean {
  return matchMedia("(hover: hover) and (pointer: fine)").matches;
}

/** Sticker grid; each sticker sends itself. Shared by the composer and the side card. */
export function stickerGrid(onPick: (emoji: string) => void, cls = ""): HTMLElement {
  return h(
    `div.sticker-grid${cls ? `.${cls}` : ""}`,
    ...stickerList().map((s) => {
      const b = h("button.stk", { type: "button", title: s.emoji, "aria-label": s.emoji }, h("img", { src: s.url, alt: s.emoji, draggable: "false", loading: "lazy" }));
      b.addEventListener("click", () => {
        flash(b, "pop");
        onPick(s.emoji);
      });
      return b;
    }),
  );
}

export class Composer {
  readonly el: HTMLElement;
  private input: HTMLTextAreaElement;
  private main: HTMLButtonElement;
  private photoBtn: HTMLButtonElement | null = null;
  private stickerBtn: HTMLButtonElement | null = null;
  private panel: HTMLElement | null = null;
  private staged = h("div.staged", { hidden: true });
  private stagedFile: File | null = null;
  private stagedUrl: string | null = null;
  private noticeEl = h("div.notice", { hidden: true, role: "status" });
  private row: HTMLElement;
  private rec: HTMLElement;
  private waitEl: HTMLElement;
  private file: HTMLInputElement;
  private voiceOn = allows("audio") && typeof MediaRecorder !== "undefined" && Boolean(navigator.mediaDevices?.getUserMedia);
  // recording
  private recorder: MediaRecorder | null = null;
  private stream: MediaStream | null = null;
  private chunks: Blob[] = [];
  private recStart = 0;
  private recTimer: number | undefined;
  private recTime = h("span.rec-time", "0:00");
  private recHint = h("span.rec-hint", icon("left"), icon("left"), icon("trash"));
  private recState: "idle" | "starting" | "hold" | "locked" = "idle";
  private downX = 0;
  private downAt = 0;
  private cancelled = false;

  constructor(private hooks: ComposerHooks) {
    this.input = h("textarea", { rows: "1", maxlength: "4000", enterkeyhint: "send", placeholder: t("chat-say"), "aria-label": t("chat-say") }) as HTMLTextAreaElement;
    this.main = h("button.main", { type: "button" }) as HTMLButtonElement;
    this.file = h("input", { type: "file", accept: "image/*", hidden: true }) as HTMLInputElement;

    const tools: HTMLElement[] = [];
    if (allows("image")) {
      this.photoBtn = h("button.tool", { type: "button", title: t("chat-attach-photo"), "aria-label": t("chat-attach-photo") }, icon("photo")) as HTMLButtonElement;
      this.photoBtn.addEventListener("click", () => this.file.click());
      this.file.addEventListener("change", () => {
        const f = this.file.files?.[0];
        this.file.value = "";
        if (f) this.stage(f);
      });
      tools.push(this.photoBtn);
    }
    const after: HTMLElement[] = [];
    if (stickerList().length) {
      this.stickerBtn = h("button.tool", { type: "button", title: t("chat-stickers"), "aria-label": t("chat-stickers"), "aria-expanded": "false" }, icon("sticker")) as HTMLButtonElement;
      this.stickerBtn.addEventListener("click", () => this.togglePanel());
      this.panel = h(
        "div.sticker-panel",
        { "data-open": "false" },
        h(
          "div.sp-in",
          stickerGrid((emoji) => {
            this.hooks.sticker(emoji);
            this.togglePanel(false);
          }),
        ),
      );
      after.push(this.stickerBtn);
    }

    this.row = h("div.row", ...tools, h("div.field", this.input), ...after);
    const recCancel = h("button.tool.rec-cancel", { type: "button", title: t("chat-voice-cancel"), "aria-label": t("chat-voice-cancel") }, icon("trash"));
    recCancel.addEventListener("click", () => this.cancelRecording());
    this.rec = h("div.rec", { hidden: true }, recCancel, h("span.rec-dot"), this.recTime, h("span.grow"), this.recHint);
    this.waitEl = h("div.waiting", { hidden: true, role: "status" }, h("span.wait-ic", icon("hourglass")), h("div", h("b", t("chat-pending-title")), h("small", t("chat-pending-line"))));

    // The main button keeps its place while recording, so a held pointer stays on it.
    this.el = h("section.composer", this.panel, this.noticeEl, this.staged, h("div.bar", this.row, this.rec, this.waitEl, this.main), this.file);

    this.input.addEventListener("input", () => {
      this.autosize();
      this.paintMain();
    });
    this.input.addEventListener("keydown", (e) => {
      if (e.key === "Enter" && !e.shiftKey && !e.isComposing && finePointer()) {
        e.preventDefault();
        this.submit();
      }
    });
    this.input.addEventListener("paste", (e) => {
      const f = [...(e.clipboardData?.files ?? [])].find((x) => x.type.startsWith("image/"));
      if (f && allows("image")) {
        e.preventDefault();
        this.stage(f);
      }
    });
    this.bindMain();
    this.paintMain();
  }

  // ---- text and the main button ----------------------------------------------

  private autosize() {
    this.input.style.height = "auto";
    this.input.style.height = `${Math.min(this.input.scrollHeight, 168)}px`;
  }

  private mode(): "send" | "mic" {
    if (this.input.value.trim() || this.stagedFile || this.recState === "locked") return "send";
    return this.voiceOn ? "mic" : "send";
  }

  private paintMain() {
    const m = this.mode();
    const empty = !this.input.value.trim() && !this.stagedFile && this.recState !== "locked";
    if (this.main.dataset.mode !== m) {
      this.main.dataset.mode = m;
      this.main.replaceChildren(icon(m === "mic" ? "mic" : "send"));
      this.main.title = m === "mic" ? t("chat-voice") : t("chat-send");
      this.main.setAttribute("aria-label", this.main.title);
      if (!reducedMotion()) flash(this.main, "pop");
    }
    this.main.disabled = m === "send" && empty;
  }

  private bindMain() {
    this.main.addEventListener("click", () => {
      if (this.main.dataset.mode === "send") this.submit();
    });
    // Hold to talk; a short tap keeps recording until send or trash.
    this.main.addEventListener("pointerdown", (e) => {
      if (this.main.dataset.mode !== "mic" || e.button !== 0) return;
      e.preventDefault();
      this.main.setPointerCapture(e.pointerId);
      this.downX = e.clientX;
      this.downAt = performance.now();
      void this.startRecording();
    });
    this.main.addEventListener("pointermove", (e) => {
      if (this.recState !== "hold" && this.recState !== "starting") return;
      const dx = Math.min(0, e.clientX - this.downX);
      this.recHint.style.transform = `translateX(${dx}px)`;
      this.rec.dataset.near = String(dx < -CANCEL_DX * 0.6);
      if (dx < -CANCEL_DX) this.cancelRecording();
    });
    const release = () => {
      // released while the browser still asks for the microphone: keep it open
      if (this.recState === "starting") return this.lock();
      if (this.recState !== "hold") return;
      if (performance.now() - this.downAt < 350) this.lock();
      else void this.finishRecording();
    };
    this.main.addEventListener("pointerup", release);
    this.main.addEventListener("pointercancel", () => {
      if (this.recState === "hold") this.cancelRecording();
    });
    this.main.addEventListener("keydown", (e) => {
      if (this.main.dataset.mode === "mic" && (e.key === "Enter" || e.key === " ")) {
        e.preventDefault();
        this.downAt = 0;
        void this.startRecording().then(() => this.lock());
      }
    });
  }

  private submit() {
    if (this.recState === "locked") return void this.finishRecording();
    const text = this.input.value.trim();
    if (this.stagedFile) {
      this.hooks.photo(this.stagedFile, text);
      this.unstage(false);
    } else if (text) {
      this.hooks.text(text);
    } else return;
    this.input.value = "";
    this.autosize();
    this.paintMain();
    this.input.focus();
  }

  // ---- photo -------------------------------------------------------------------

  stage(file: File) {
    if (!allows("image") || !file.type.startsWith("image/")) return;
    this.unstage(true);
    this.stagedFile = file;
    this.stagedUrl = URL.createObjectURL(file);
    const x = h("button.unstage", { type: "button", title: t("chat-remove"), "aria-label": t("chat-remove") }, icon("x"));
    x.addEventListener("click", () => {
      this.unstage(true);
      this.paintMain();
    });
    this.staged.replaceChildren(h("span.thumb", h("img", { src: this.stagedUrl, alt: "" }), x));
    this.staged.hidden = false;
    flash(this.staged, "rise");
    this.input.placeholder = t("chat-caption");
    this.paintMain();
    this.input.focus();
  }

  /** `revoke` is false when the bubble keeps showing the file. */
  private unstage(revoke: boolean) {
    if (revoke && this.stagedUrl) URL.revokeObjectURL(this.stagedUrl);
    this.stagedFile = null;
    this.stagedUrl = null;
    this.staged.hidden = true;
    this.staged.replaceChildren();
    this.input.placeholder = t("chat-say");
  }

  // ---- stickers ----------------------------------------------------------------

  togglePanel(open?: boolean) {
    if (!this.panel || !this.stickerBtn) return;
    const on = open ?? this.panel.dataset.open !== "true";
    this.panel.dataset.open = String(on);
    this.stickerBtn.setAttribute("aria-expanded", String(on));
    this.stickerBtn.classList.toggle("on", on);
  }

  // ---- voice -------------------------------------------------------------------

  private async startRecording() {
    if (this.recState !== "idle") return;
    this.recState = "starting";
    this.cancelled = false;
    this.togglePanel(false);
    let stream: MediaStream;
    try {
      stream = await navigator.mediaDevices.getUserMedia({ audio: true });
    } catch {
      this.recState = "idle";
      flash(this.main, "shake");
      this.notice(t("chat-mic-blocked"), "error");
      return;
    }
    if (this.cancelled) {
      for (const tr of stream.getTracks()) tr.stop();
      this.recState = "idle";
      return;
    }
    const mime = pickMime();
    this.stream = stream;
    this.chunks = [];
    this.recorder = new MediaRecorder(stream, mime ? { mimeType: mime } : undefined);
    this.recorder.addEventListener("dataavailable", (e) => {
      if (e.data.size) this.chunks.push(e.data);
    });
    this.recorder.start(250);
    this.recStart = performance.now();
    // a quick release may have locked it while the microphone was starting
    const locked = (this.recState as string) === "locked";
    if (!locked) this.recState = "hold";
    this.showRec(true);
    if (locked) {
      this.rec.dataset.locked = "true";
      this.paintMain();
    }
    this.recTimer = window.setInterval(() => {
      const s = (performance.now() - this.recStart) / 1000;
      this.recTime.textContent = fmtDuration(Math.floor(s));
      if (s >= MAX_RECORD_S) void this.finishRecording();
    }, 250);
  }

  private showRec(on: boolean) {
    this.row.hidden = on;
    this.rec.hidden = !on;
    this.el.dataset.mode = on ? "rec" : "";
    this.recHint.style.transform = "";
    this.rec.dataset.near = "false";
    this.recTime.textContent = "0:00";
    if (on) flash(this.rec, "rise");
  }

  private lock() {
    if (this.recState === "starting") {
      // still waiting for the microphone: lock as soon as it starts
      this.recState = "locked";
      return;
    }
    if (this.recState !== "hold") return;
    this.recState = "locked";
    this.rec.dataset.locked = "true";
    this.paintMain();
  }

  private stopTracks() {
    clearInterval(this.recTimer);
    for (const tr of this.stream?.getTracks() ?? []) tr.stop();
    this.stream = null;
  }

  private reset() {
    this.recorder = null;
    this.recState = "idle";
    delete this.rec.dataset.locked;
    this.showRec(false);
    this.paintMain();
  }

  cancelRecording() {
    this.cancelled = true;
    if (this.recState === "starting") {
      this.recState = "idle";
      return;
    }
    if (this.recState === "idle") return;
    try {
      this.recorder?.stop();
    } catch {
      // already stopped
    }
    this.stopTracks();
    flash(this.rec, "shake");
    this.reset();
  }

  private async finishRecording() {
    const r = this.recorder;
    if (!r) return;
    const secs = (performance.now() - this.recStart) / 1000;
    const done = new Promise<void>((ok) => r.addEventListener("stop", () => ok(), { once: true }));
    try {
      r.stop();
    } catch {
      // already stopped
    }
    this.stopTracks();
    this.reset();
    await done;
    if (secs < 0.6 || !this.chunks.length) return;
    const mime = (r.mimeType || this.chunks[0].type || "audio/webm").split(";")[0];
    this.hooks.voice(new Blob(this.chunks, { type: mime }), Math.round(secs), mime);
  }

  // ---- states --------------------------------------------------------------------

  /** A line above the input: receipt notices and errors. */
  notice(text: string | null, kind: "info" | "error" | "wait" = "info") {
    if (!text) {
      this.noticeEl.hidden = true;
      return;
    }
    const close = h("button.n-close", { type: "button", "aria-label": t("chat-close") }, icon("x"));
    close.addEventListener("click", () => (this.noticeEl.hidden = true));
    this.noticeEl.dataset.kind = kind;
    this.noticeEl.replaceChildren(icon(kind === "error" ? "alert" : kind === "wait" ? "hourglass" : "chat"), h("span", text), close);
    this.noticeEl.hidden = false;
    flash(this.noticeEl, "rise");
  }

  /** Waiting for approval: the input makes room for the hourglass. */
  setWaiting(on: boolean) {
    const was = !this.waitEl.hidden;
    if (was === on) {
      if (on) flash(this.waitEl, "shake");
      return;
    }
    this.waitEl.hidden = !on;
    this.row.hidden = on;
    this.main.hidden = on;
    this.el.dataset.mode = on ? "wait" : "";
    if (on) this.togglePanel(false);
    flash(on ? this.waitEl : this.row, "rise");
  }

  focus() {
    if (finePointer()) this.input.focus();
  }
}
