import { defineConfig } from 'vite';

/** WebView2 reads woff2, so KaTeX's older font formats are never used. */
const woff2Only = {
  name: 'woff2-only',
  enforce: 'pre' as const,
  transform(code: string, id: string) {
    if (!/katex[^?]*\.css/.test(id)) return null;
    return code.replace(/,\s*url\([^)]*\.(?:woff|ttf)\)\s*format\((['"]?)(?:woff|truetype)\1\)/g, '');
  }
};

export default defineConfig({
  plugins: [woff2Only],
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
