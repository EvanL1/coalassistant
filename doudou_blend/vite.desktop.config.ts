import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

export default defineConfig({
  root: "desktop",
  base: "./",
  server: { host: "127.0.0.1", port: 1421, strictPort: true },
  plugins: [react()],
  build: { outDir: "../desktop-dist", emptyOutDir: true },
});
