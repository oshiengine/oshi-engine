import { defineConfig } from "vite";

// The build goes into the `novel` module (modules/novel/ui), which the engine
// serves at /novel/ or at the root of OSHI_NOVEL_URL. Paths are relative so
// one build works in both places. The Live2D renderer is its own chunk and
// loads only when a model is shown. `npm run dev` proxies the API.
export default defineConfig({
  base: "./",
  server: {
    proxy: {
      "/v1": { target: "http://127.0.0.1:7420", ws: true },
      "/health": "http://127.0.0.1:7420",
    },
  },
  build: { outDir: "../ui", emptyOutDir: true, chunkSizeWarningLimit: 1500 },
});
