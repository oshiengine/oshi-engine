import { defineConfig } from "vite";

// The build goes into the `settings` module (modules/settings/ui), which the
// engine serves at /settings/ or at the root of OSHI_SETTINGS_URL. Paths are
// relative so the same build works in both places; routing is hash based.
// `npm run dev` proxies the API to a local engine.
export default defineConfig({
  base: "./",
  server: {
    proxy: {
      "/v1": { target: "http://127.0.0.1:7420", ws: true },
      "/health": "http://127.0.0.1:7420",
    },
  },
  build: { outDir: "../modules/settings/ui", emptyOutDir: true },
});
