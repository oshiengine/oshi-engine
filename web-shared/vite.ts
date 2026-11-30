// Vite settings every UI part uses. Asset paths are relative, so one build
// works at the part's route and at the root of its own domain. `@shared/...`
// imports resolve through the tsconfig paths, and the dev server may read
// web-shared. `npm run dev` proxies the API to a local engine.

export function uiConfig(o: { shared: string; outDir: string; build?: { chunkSizeWarningLimit?: number } }) {
  return {
    base: "./",
    resolve: { tsconfigPaths: true },
    server: {
      fs: { allow: [".", o.shared] },
      proxy: {
        "/v1": { target: "http://127.0.0.1:7420", ws: true },
        "/health": "http://127.0.0.1:7420",
      },
    },
    build: { outDir: o.outDir, emptyOutDir: true, ...o.build },
  };
}
