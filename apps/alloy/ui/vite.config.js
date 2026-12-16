import { defineConfig } from "vite";
import { sveltekit } from "@sveltejs/kit/vite";
import adapter from "@sveltejs/adapter-static";
import tailwindcss from "@tailwindcss/vite";
import process from "node:process";
const host = process.env.TAURI_DEV_HOST;

// https://vite.dev/config/
export default defineConfig(() => ({
  // Tailwind v4 runs as a Vite plugin; it compiles src/app.css (the shadcn-svelte token bridge).
  // SvelteKit 3 keeps its configuration in the Vite plugin (svelte.config.js is gone).
  plugins: [
    tailwindcss(),
    sveltekit({
      // SvelteKit 3 dropped the automatic $lib alias (#lib + package.json imports is the default);
      // the app's src/lib and src/routes still import $lib, so keep the alias explicit.
      alias: { $lib: "./src/lib" },
      adapter: adapter({ fallback: "index.html" }),
    }),
  ],

  test: {
    environment: "jsdom",
  },

  // Vitest must resolve Svelte's browser build for component tests; the SvelteKit build sets its
  // own conditions per environment, so this only applies while tests run.
  ...(process.env.VITEST ? { resolve: { conditions: ["browser"] } } : {}),

  // Vite options tailored for Tauri development and only applied in `tauri dev` or `tauri build`
  //
  // 1. prevent Vite from obscuring rust errors
  clearScreen: false,
  // 2. tauri expects a fixed port, fail if that port is not available
  server: {
    port: 1420,
    strictPort: true,
    host: host || "127.0.0.1",
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      // 3. tell Vite to ignore watching `src-tauri`
      ignored: ["**/src-tauri/**"],
    },
  },
}));
