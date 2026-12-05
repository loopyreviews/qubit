import { holocron } from '@holocron.so/vite';
import { defineConfig } from 'vite';

// The public docs at docs.usequbit.app. Pages are MDX under ./pages; docs.json is the navigation.
export default defineConfig({
  clearScreen: false,
  plugins: [holocron({ pagesDir: './pages' })],
});
