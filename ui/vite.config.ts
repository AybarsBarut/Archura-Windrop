import { defineConfig } from 'vite';

// One bundle serves every WebView2 window; windrop-desktop embeds ui/dist/
// and routes by window label / ?view=<name>, so asset paths stay relative.
export default defineConfig({
  base: './',
  clearScreen: false,
  server: {
    port: 5173,
    strictPort: true,
  },
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    target: 'es2022',
    assetsInlineLimit: 8192,
    sourcemap: false,
    cssCodeSplit: false,
  },
});
