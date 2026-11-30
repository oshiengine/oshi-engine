import { defineConfig } from "vite";
import { uiConfig } from "../web-shared/vite";

// The build goes into the `settings` module (modules/settings/ui), which the
// engine serves at /settings/ or at the root of OSHI_SETTINGS_URL. Routing
// is hash based.
export default defineConfig(uiConfig({ shared: "../web-shared", outDir: "../modules/settings/ui" }));
