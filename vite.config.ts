import { defineConfig } from 'vite';
import { resolve } from 'path';

const apiTarget = process.env.VITE_API_URL || 'http://127.0.0.1:3000';

export default defineConfig({
  resolve: {
    alias: {
      '@': resolve(__dirname, 'src'),
    },
  },
  build: {
    target: 'es2022',
    outDir: 'dist',
    emptyOutDir: true,
  },
  server: {
    port: 3001,
    open: false,
    proxy: {
      '/api': {
        target: apiTarget,
        changeOrigin: false,
        ws: true,
      },
      '/media': {
        target: apiTarget,
        changeOrigin: false,
      },
      '/health': {
        target: apiTarget,
        changeOrigin: false,
      },
    },
  },
});
