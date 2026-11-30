import { defineConfig } from "vite";

// The build goes into the `webchat` module (modules/webchat/ui), which the
// engine serves at / or at the root of OSHI_CHAT_URL. Paths are relative so
// one build works in both places. `npm run dev` proxies the API.
export default defineConfig({
  base: "./",
  server: {
    proxy: {
      "/v1": { target: "http://127.0.0.1:7420", ws: true },
      "/health": "http://127.0.0.1:7420",
    },
  },
  build: { outDir: "../ui", emptyOutDir: true },
});
