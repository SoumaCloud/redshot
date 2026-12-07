import { defineConfig } from '@playwright/test';
export default defineConfig({ testDir: 'tests', timeout: 10_000, expect: { timeout: 1_000 },
  use: { channel: process.env.PW_CHANNEL || 'chrome', headless: true } });
