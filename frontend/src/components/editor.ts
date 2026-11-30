// Long text editor with a save button that shows clean, unsaved and saved.

import { flash, h } from "@shared/dom";
import { t } from "@shared/i18n";
import { icon } from "../icons";
import { errorLine } from "./controls";
import { usage } from "./meters";

export interface EditorOpts {
  value: string;
  save: (text: string) => Promise<string | void>;
  max?: number;
  placeholder?: string;
  readOnly?: boolean;
  cls?: string;
}

export function textEditor(o: EditorOpts) {
  let saved = o.value;
  const area = h("textarea", { spellcheck: "true", placeholder: o.placeholder ?? "", readonly: o.readOnly }) as HTMLTextAreaElement;
  area.value = o.value;
  const use = o.max ? usage() : null;
  const label = h("span", t("ui-saved"));
  const saveBtn = h("button.btn.save", { type: "button", "data-state": "clean", disabled: o.readOnly }, icon("check", "i-saved"), icon("save", "i-save"), label);
  const revert = h("button.btn.quiet.revert", { type: "button", title: t("ui-revert"), hidden: true }, icon("undo"), h("span", t("ui-revert")));
  const foot = h("div.ed-foot", use?.el ?? h("span"), h("span.grow"), revert, saveBtn);
  const el = h(`div.editor${o.cls ? `.${o.cls}` : ""}`, area, foot);

  const paint = () => {
    const dirty = area.value !== saved;
    if (saveBtn.dataset.state !== "busy") {
      saveBtn.dataset.state = dirty ? "dirty" : saveBtn.dataset.state === "saved" ? "saved" : "clean";
      label.textContent = dirty ? t("ui-save") : t("ui-saved");
    }
    revert.hidden = !dirty;
    el.dataset.dirty = String(dirty);
    use?.set([...area.value].length, o.max ?? 0);
  };

  const doSave = async () => {
    if (area.value === saved || saveBtn.dataset.state === "busy") return;
    el.querySelector(":scope > .err")?.remove();
    saveBtn.dataset.state = "busy";
    saveBtn.setAttribute("disabled", "");
    try {
      const text = area.value;
      const back = await o.save(text);
      saved = typeof back === "string" ? back : text;
      if (area.value === text) area.value = saved;
      saveBtn.dataset.state = "saved";
      flash(saveBtn, "pop");
    } catch (e) {
      saveBtn.dataset.state = "dirty";
      flash(saveBtn, "shake");
      el.append(errorLine(e));
    } finally {
      saveBtn.removeAttribute("disabled");
      paint();
    }
  };

  area.addEventListener("input", () => {
    if (saveBtn.dataset.state === "saved") saveBtn.dataset.state = "clean";
    paint();
  });
  area.addEventListener("keydown", (e) => {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") {
      e.preventDefault();
      doSave();
    }
  });
  saveBtn.addEventListener("click", doSave);
  revert.addEventListener("click", () => {
    area.value = saved;
    paint();
    flash(area, "restored");
  });
  paint();
  return {
    el,
    area,
    isDirty: () => area.value !== saved,
    setValue(v: string) {
      saved = v;
      area.value = v;
      paint();
    },
  };
}
