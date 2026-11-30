import { defineConfig } from "vite";
import { uiConfig } from "../../../web-shared/vite";

// The build goes into the `novel` module (modules/novel/ui), which the engine
// serves at /novel/ or at the root of OSHI_NOVEL_URL. The Live2D renderer is
// its own chunk and loads only when a model is shown.
export default defineConfig(uiConfig({ shared: "../../../web-shared", outDir: "../ui", build: { chunkSizeWarningLimit: 1500 } }));
