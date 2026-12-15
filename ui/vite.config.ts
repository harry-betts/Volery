import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

// VOLERY_DEV_PORT / VOLERY_SERVER let a second copy run beside the usual one.
const server = process.env.VOLERY_SERVER ?? "http://127.0.0.1:7878";

export default defineConfig({
  plugins: [react(), tailwindcss()],
  worker: { format: "es" },
  server: {
    port: Number(process.env.VOLERY_DEV_PORT ?? 5173),
    strictPort: true,
    // Dev: the Volery server runs separately (cargo run -p volery-server).
    proxy: {
      "/v1": { target: server, ws: true },
      "/download": { target: server },
    },
  },
  build: { target: "es2022" },
});
