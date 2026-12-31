<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import Logo from '../components/Logo.vue'
import Icon from '../components/Icon.vue'
import { api, ApiError } from '../api'
import { setSession } from '../session'
import { startLive } from '../live'
import { theme, toggleTheme } from '../theme'

const router = useRouter()
const route = useRoute()
const username = ref('')
const password = ref('')
const loading = ref(false)
const error = ref('')
const setupRequired = ref(false)
const siteName = ref('openendpoint')

// Optional 2FA step state (Google Authenticator / recovery code)
const twoFaStep = ref(false)
const challengeToken = ref('')
const twoFaCode = ref('')
const useRecovery = ref(false)

onMounted(async () => {
  try {
    const health = await api<{ setup_required: boolean; site_name: string }>('/health')
    setupRequired.value = health.setup_required
    siteName.value = health.site_name || 'openendpoint'
    if (health.setup_required) router.replace('/setup')
  } catch {
    error.value = 'Cannot reach the openendpoint server.'
  }
})

async function submit() {
  error.value = ''
  if (!username.value.trim() || !password.value) {
    error.value = 'Enter your username and password.'
    return
  }
  loading.value = true
  try {
    const res = await api<{
      requires_2fa?: boolean
      challenge_token?: string
      id?: string
      token?: string
      username?: string
      role?: string
      totp_enabled?: boolean
    }>('/auth/login', {
      method: 'POST',
      body: { username: username.value.trim(), password: password.value },
    })
    if (res.requires_2fa && res.challenge_token) {
      challengeToken.value = res.challenge_token
      twoFaCode.value = ''
      useRecovery.value = false
      twoFaStep.value = true
      return
    }
    if (!res.token || !res.id || !res.username || !res.role) {
      error.value = 'Unexpected authentication response.'
      return
    }
    setSession(res.token, {
      id: res.id,
      username: res.username,
      role: res.role,
      totp_enabled: Boolean(res.totp_enabled),
    })
    startLive()
    const redirect = typeof route.query.redirect === 'string' ? route.query.redirect : '/'
    router.push(redirect)
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Sign in failed.'
  } finally {
    loading.value = false
  }
}

async function submit2Fa() {
  error.value = ''
  const code = twoFaCode.value.trim()
  if (!code) {
    error.value = useRecovery.value
      ? 'Enter one of your backup recovery codes.'
      : 'Enter the 6-digit code from Google Authenticator.'
    return
  }
  loading.value = true
  try {
    const res = await api<{
      id: string
      token: string
      username: string
      role: string
      totp_enabled?: boolean
    }>('/auth/login/2fa', {
      method: 'POST',
      body: { challenge_token: challengeToken.value, code },
    })
    setSession(res.token, {
      id: res.id,
      username: res.username,
      role: res.role,
      totp_enabled: Boolean(res.totp_enabled),
    })
    startLive()
    const redirect = typeof route.query.redirect === 'string' ? route.query.redirect : '/'
    router.push(redirect)
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Verification failed.'
  } finally {
    loading.value = false
  }
}

function cancel2Fa() {
  twoFaStep.value = false
  challengeToken.value = ''
  twoFaCode.value = ''
  error.value = ''
}
</script>

<template>
  <div class="auth-page">
    <section class="auth-art">
      <div class="auth-art-inner">
        <div class="auth-logo">
          <Logo />
          <div>
            <div class="brand-name">openendpoint</div>
            <div class="brand-sub">endpoint cybersecurity</div>
          </div>
        </div>
        <h1 class="auth-hero-title">
          Unified endpoint visibility.<br />
          <em>Modular security reporting.</em>
        </h1>
        <p class="auth-hero-text">
          A multi-tool control plane for IT security endpoint reporting across your Windows and Linux fleet —
          hardware monitoring, computer log recording, alerting, and cost analytics without antivirus bloat.
        </p>
        <div class="auth-features">
          <div class="auth-feature"><Icon name="cpu" /> Tool 1 · Hardware &amp; Energy</div>
          <div class="auth-feature"><Icon name="terminal" /> Tool 2 · Logs</div>
          <div class="auth-feature"><Icon name="box" /> Tool 3 · Computer Inventory</div>
          <div class="auth-feature"><Icon name="monitor" /> Tool 4 · Remote &amp; Software</div>
          <div class="auth-feature"><Icon name="bell" /> Tool 5 · Alerting</div>
          <div class="auth-feature"><Icon name="file" /> Tool 6 · Reporting</div>
        </div>
      </div>
      <div class="faint" style="position: relative; z-index: 2; font-size: 11px; letter-spacing: 0.08em">
        openendpoint · endpoint cybersecurity
      </div>
    </section>

    <section class="auth-form-side">
      <div class="auth-theme-corner">
        <button class="btn btn-icon theme-toggle" :title="theme.mode === 'light' ? 'Switch to dark mode' : 'Switch to light mode'" @click="toggleTheme">
          <Icon :name="theme.mode === 'light' ? 'moon' : 'sun'" :size="16" />
        </button>
      </div>
      <div class="auth-card">
        <div class="auth-logo">
          <Logo />
          <div>
            <div class="brand-name">openendpoint</div>
            <div class="brand-sub">endpoint cybersecurity</div>
          </div>
        </div>
        <h2 class="auth-title">{{ twoFaStep ? 'Two-Factor Verification' : 'Welcome back' }}</h2>
        <p class="auth-sub">
          <template v-if="twoFaStep">
            {{ useRecovery ? `Enter a one-time recovery code for ${username}.` : `Open Google Authenticator and enter the 6-digit code for ${username}.` }}
          </template>
          <template v-else>Sign in to the {{ siteName }} control plane.</template>
        </p>

        <form v-if="!twoFaStep" class="auth-form" @submit.prevent="submit">
          <div v-if="error" class="auth-error">{{ error }}</div>
          <div class="field">
            <label class="label" for="username">Username</label>
            <input id="username" v-model="username" class="input" autocomplete="username" placeholder="operator" autofocus />
          </div>
          <div class="field">
            <label class="label" for="password">Password</label>
            <input
              id="password"
              v-model="password"
              class="input"
              type="password"
              autocomplete="current-password"
              placeholder="••••••••"
            />
          </div>
          <button class="btn btn-primary" type="submit" :disabled="loading" style="margin-top: 4px">
            <span v-if="loading" class="spinner"></span>
            <Icon v-else name="lock" :size="16" />
            {{ loading ? 'Authenticating…' : 'Sign in' }}
          </button>
        </form>

        <form v-else class="auth-form" @submit.prevent="submit2Fa">
          <div v-if="error" class="auth-error">{{ error }}</div>
          <div class="field">
            <label class="label" for="totp-code">{{ useRecovery ? 'Recovery code' : '6-digit Authenticator code' }}</label>
            <input
              id="totp-code"
              v-model="twoFaCode"
              class="input mono"
              :inputmode="useRecovery ? 'text' : 'numeric'"
              autocomplete="one-time-code"
              :placeholder="useRecovery ? 'XXXX-XXXX' : '123456'"
              style="font-size: 18px; letter-spacing: 0.16em; text-align: center"
              autofocus
            />
          </div>
          <button class="btn btn-primary" type="submit" :disabled="loading" style="margin-top: 4px">
            <span v-if="loading" class="spinner"></span>
            <Icon v-else name="shield" :size="16" />
            {{ loading ? 'Verifying…' : 'Verify & Sign in' }}
          </button>
          <div class="between" style="margin-top: 6px; font-size: 12px">
            <button type="button" class="btn btn-sm" @click="cancel2Fa">← Back</button>
            <button type="button" class="btn btn-sm" @click="useRecovery = !useRecovery; twoFaCode = ''; error = ''">
              {{ useRecovery ? 'Use 6-digit app code' : 'Use backup recovery code' }}
            </button>
          </div>
        </form>

        <p v-if="setupRequired" class="auth-note">
          This instance has not been initialized.
          <RouterLink to="/setup">Create the administrator account →</RouterLink>
        </p>
        <p v-else class="auth-note">
          OpenEndpoint stores credentials in PostgreSQL with Argon2 hashing. Session tokens expire after 7 days.
        </p>
        <p class="auth-note" style="margin-top: 6px">
          Lost access? Set <code>OPENENDPOINT_ADMIN_PASSWORD</code> and
          <code>OPENENDPOINT_ADMIN_SYNC=true</code> in <code>.env</code>, then run
          <code>docker compose up -d</code>.
        </p>
      </div>
    </section>
  </div>
</template>
