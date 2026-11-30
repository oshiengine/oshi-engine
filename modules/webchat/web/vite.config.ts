import { defineConfig } from "vite";
import { uiConfig } from "../../../web-shared/vite";

// The build goes into the `webchat` module (modules/webchat/ui), which the
// engine serves at / or at the root of OSHI_CHAT_URL.
export default defineConfig(uiConfig({ shared: "../../../web-shared", outDir: "../ui" }));
