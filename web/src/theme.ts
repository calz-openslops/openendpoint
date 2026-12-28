import { reactive } from 'vue'

export type ThemeMode = 'light' | 'dark'

const THEME_KEY = 'openendpoint.theme'

function readInitialTheme(): ThemeMode {
  try {
    const saved = localStorage.getItem(THEME_KEY)
    if (saved === 'light' || saved === 'dark') return saved
  } catch {
    /* ignore storage errors */
  }
  return 'light'
}

export const theme = reactive<{ mode: ThemeMode }>({
  mode: readInitialTheme(),
})

export function applyTheme(mode: ThemeMode) {
  theme.mode = mode
  document.documentElement.dataset.theme = mode
  const meta = document.querySelector('meta[name="theme-color"]')
  if (meta) {
    meta.setAttribute('content', mode === 'dark' ? '#2C2C2C' : '#fbfbfe')
  }
  try {
    localStorage.setItem(THEME_KEY, mode)
  } catch {
    /* ignore */
  }
}

export function toggleTheme() {
  applyTheme(theme.mode === 'light' ? 'dark' : 'light')
}

export function initTheme() {
  applyTheme(theme.mode)
}
