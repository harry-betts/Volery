import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

export default defineConfig({
  plugins: [react(), tailwindcss()],
  worker: { format: "es" },
  server: {
    port: 5173,
    strictPort: true,
    // Dev: the Volery server runs separately (cargo run -p volery-server).
    proxy: {
      "/v1": { target: "http://127.0.0.1:7878", ws: true },
      "/download": { target: "http://127.0.0.1:7878" },
    },
  },
  build: { target: "es2022" },
});
