# Frontend

`frontend/` is the optional settings UI: Vite + TypeScript, no framework, built into `<data>/ui` and served by the engine at `/ui`. Everything it does goes through the public API, so anything in the UI can also be done with the CLI.

## Layout

- Settings are designed for 16:9 first: a narrow icon rail on the left, the content on the right, no page scroll when a form fits.
- Chat views (web chat, novel mode) are designed for 1:2 portrait first.
- Use the whole space. No centered narrow columns on wide screens, no decorative hero blocks.

## Look

- Minimal, rounded (radius tokens `--r-s`, `--r-m`, `--r-l`), modern system font stack.
- No animations or transitions.
- Three themes from the same tokens: `dark`, `oled` (pure black background, for OLED screens), `light`. The theme is stored in `localStorage` and set as `data-theme` on `<html>`.

## Behaviour

- Every control shows what it does with an icon or a preview, not with help text.
- After an action the result is visible in place: a saved field shows its saved state, a deleted row offers undo in the same spot.
- Follow-up actions sit next to the thing they act on, so the eyes do not travel.
- Every string comes from `GET /v1/i18n/{locale}` (`locales/<lang>/ui.ftl`). No hard-coded text.

## Login

The UI asks for an API key and keeps it in `localStorage`. A login module with username and password is planned; its test login is `admin` / `admin`.
