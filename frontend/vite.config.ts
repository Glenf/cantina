import adapter from '@sveltejs/adapter-static';
import { sveltekit } from '@sveltejs/kit/vite';
import cloudflare from '@cloudflare/oxlint-config/vite-plus';
import { defineConfig } from 'vite-plus';

export default defineConfig({
  plugins: [
    sveltekit({
      adapter: adapter({
        pages: 'build',
        assets: 'build',
        fallback: 'index.html',
      }),
    }),
  ],

  fmt: {
    printWidth: 100,
    tabWidth: 2,
    singleQuote: true,
    semi: true,
    trailingComma: 'all',
    ignorePatterns: ['build/**', '.svelte-kit/**', 'src/lib/types/api.generated.ts'],
  },

  lint: {
    extends: [cloudflare],
    env: cloudflare.env,
    globals: {
      $state: 'readonly',
      $derived: 'readonly',
      $effect: 'readonly',
      $props: 'readonly',
      $bindable: 'readonly',
      $inspect: 'readonly',
      $host: 'readonly',
    },
    ignorePatterns: [
      ...(cloudflare.ignorePatterns ?? []),
      'build/**',
      '.svelte-kit/**',
      'eslint.config.js',
    ],
    options: {
      typeAware: true,
      typeCheck: true,
    },
    rules: {
      'import/no-unassigned-import': ['error', { allow: ['**/*.css'] }],
    },
    overrides: [
      {
        files: ['src/lib/types/api.generated.ts'],
        rules: {
          // openapi-typescript emits `headers: { readonly [name: string]: unknown }` per operation.
          'quality/no-unsafe-dictionary-type': 'off',
          // ...and `readonly T[]` for every array field.
          'typescript/array-type': 'off',
        },
      },
    ],
  },

  test: {
    // The theme contract test reads theme.css as text; Vitest blanks other CSS.
    css: { include: [/\/src\/lib\/themes\/[^/]+\/theme\.css/] },
  },

  staged: {
    '*': 'vp check --fix',
  },

  server: {
    proxy: {
      '/api/ws': {
        target: 'ws://127.0.0.1:3000',
        ws: true,
        changeOrigin: true,
      },
      '/api': {
        target: 'http://127.0.0.1:3000',
        changeOrigin: true,
      },
    },
  },
});
