import { defineConfig } from 'vite';

export default defineConfig({
  clearScreen: false,
  server: {
    host: '127.0.0.1',
    port: 1420,
    strictPort: true,
    // Cargo writes and locks binaries under target/ while `npm run dev` builds;
    // watching them crashes Vite on Windows with EBUSY. Rust sources are watched by Tauri.
    watch: { ignored: ['**/target/**', '**/src-tauri/**'] }
  },
  build: { target: 'es2022', sourcemap: false }
});
