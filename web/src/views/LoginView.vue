<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import Logo from '../components/Logo.vue'
import Icon from '../components/Icon.vue'
import { api, ApiError } from '../api'
import { setSession } from '../session'
import { startLive } from '../live'

const router = useRouter()
const route = useRoute()
const username = ref('')
const password = ref('')
const loading = ref(false)
const error = ref('')
const setupRequired = ref(false)
const siteName = ref('Phoenix')

onMounted(async () => {
  try {
    const health = await api<{ setup_required: boolean; site_name: string }>('/health')
    setupRequired.value = health.setup_required
    siteName.value = health.site_name || 'Phoenix'
    if (health.setup_required) router.replace('/setup')
  } catch {
    error.value = 'Cannot reach the Phoenix server.'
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
    const res = await api<{ id: string; token: string; username: string; role: string }>('/auth/login', {
      method: 'POST',
      body: { username: username.value.trim(), password: password.value },
    })
    setSession(res.token, { id: res.id, username: res.username, role: res.role })
    startLive()
    const redirect = typeof route.query.redirect === 'string' ? route.query.redirect : '/'
    router.push(redirect)
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Sign in failed.'
  } finally {
    loading.value = false
  }
}
</script>

<template>
  <div class="auth-page">
    <section class="auth-art">
      <div class="auth-art-inner">
        <div class="auth-logo">
          <Logo />
          <div>
            <div class="brand-name">PHOENIX</div>
            <div class="brand-sub">Telemetry · Security</div>
          </div>
        </div>
        <h1 class="auth-hero-title">
          Observe every watt.<br />
          <em>Catch every threat.</em>
        </h1>
        <p class="auth-hero-text">
          A single pane of glass for PC and server fleets — live power draw, thermals, network activity,
          security events, and cost analytics, streamed from lightweight native agents.
        </p>
        <div class="auth-features">
          <div class="auth-feature"><Icon name="bolt" /> Power &amp; energy tracking</div>
          <div class="auth-feature"><Icon name="shield" /> Security log intelligence</div>
          <div class="auth-feature"><Icon name="activity" /> Live hardware telemetry</div>
          <div class="auth-feature"><Icon name="send" /> Telegram alerting</div>
          <div class="auth-feature"><Icon name="chart" /> Custom analysis studio</div>
          <div class="auth-feature"><Icon name="file" /> Weekly &amp; monthly reports</div>
        </div>
      </div>
      <div class="faint" style="position: relative; z-index: 2; font-size: 11px; letter-spacing: 0.12em">
        PHOENIX CORE · RUST + VUE
      </div>
    </section>

    <section class="auth-form-side">
      <div class="auth-card">
        <div class="auth-logo">
          <Logo />
          <div>
            <div class="brand-name">PHOENIX</div>
            <div class="brand-sub">{{ siteName }}</div>
          </div>
        </div>
        <h2 class="auth-title">Welcome back</h2>
        <p class="auth-sub">Sign in to the {{ siteName }} control plane.</p>

        <form class="auth-form" @submit.prevent="submit">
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

        <p v-if="setupRequired" class="auth-note">
          This instance has not been initialized.
          <RouterLink to="/setup">Create the administrator account →</RouterLink>
        </p>
        <p v-else class="auth-note">
          Phoenix stores credentials locally with Argon2 hashing. Session tokens expire after 7 days.
        </p>
        <p class="auth-note" style="margin-top: 6px">
          Lost access? Set <code>PHOENIX_ADMIN_PASSWORD</code> and
          <code>PHOENIX_ADMIN_SYNC=true</code> in <code>.env</code>, then run
          <code>docker compose up -d</code>.
        </p>
      </div>
    </section>
  </div>
</template>
