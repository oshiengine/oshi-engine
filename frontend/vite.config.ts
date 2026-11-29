import { defineConfig } from "vite";

// Served by the engine at /ui. `npm run dev` proxies the API to a local engine.
export default defineConfig({
  base: "/ui/",
  server: {
    proxy: {
      "/v1": { target: "http://127.0.0.1:7420", ws: true },
      "/health": "http://127.0.0.1:7420",
    },
  },
  build: { outDir: "dist", emptyOutDir: true },
});
