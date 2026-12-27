import { defineConfig } from "vite";
import { fileURLToPath } from "node:url";
import { resolve } from "node:path";

const __dirname = fileURLToPath(new URL(".", import.meta.url));

export default defineConfig({
  fixed: true,
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**"] },
  },
  build: {
    target: "es2022",
    outDir: "dist",
    rollupOptions: {
      // Multi-page: main app + profile OSD overlay window (osd.html).
      input: {
        main: resolve(__dirname, "index.html"),
        osd: resolve(__dirname, "osd.html"),
      },
    },
  },
});