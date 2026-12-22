<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { useRouter } from 'vue-router'
import Logo from '../components/Logo.vue'
import Icon from '../components/Icon.vue'
import { api, ApiError } from '../api'
import { setSession } from '../session'
import { startLive } from '../live'

const router = useRouter()
const username = ref('admin')
const password = ref('')
const confirm = ref('')
const loading = ref(false)
const error = ref('')

onMounted(async () => {
  try {
    const health = await api<{ setup_required: boolean }>('/health')
    if (!health.setup_required) router.replace('/login')
  } catch {
    error.value = 'Cannot reach the Phoenix server.'
  }
})

async function submit() {
  error.value = ''
  if (username.value.trim().length < 3) {
    error.value = 'Username must be at least 3 characters.'
    return
  }
  if (password.value.length < 8) {
    error.value = 'Password must be at least 8 characters.'
    return
  }
  if (password.value !== confirm.value) {
    error.value = 'Passwords do not match.'
    return
  }
  loading.value = true
  try {
    const res = await api<{ id: string; token: string; username: string; role: string }>('/auth/setup', {
      method: 'POST',
      body: { username: username.value.trim(), password: password.value },
    })
    setSession(res.token, { id: res.id, username: res.username, role: res.role })
    startLive()
    router.push('/')
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Initialization failed.'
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
            <div class="brand-sub">First-run setup</div>
          </div>
        </div>
        <h1 class="auth-hero-title">
          Initialize your<br />
          <em>control plane.</em>
        </h1>
        <p class="auth-hero-text">
          Create the administrator account. Next you will enroll agents, set your electricity rate,
          and connect Telegram for instant security alerts.
        </p>
        <div class="auth-features">
          <div class="auth-feature"><Icon name="database" /> SQLite storage, zero setup</div>
          <div class="auth-feature"><Icon name="lock" /> Argon2 password hashing</div>
          <div class="auth-feature"><Icon name="monitor" /> Linux + Windows agents</div>
          <div class="auth-feature"><Icon name="refresh" /> Self-updating fleet</div>
        </div>
      </div>
      <div class="faint" style="position: relative; z-index: 2; font-size: 11px; letter-spacing: 0.12em">
        SECURE BY DEFAULT
      </div>
    </section>

    <section class="auth-form-side">
      <div class="auth-card">
        <div class="auth-logo">
          <Logo />
          <div>
            <div class="brand-name">PHOENIX</div>
            <div class="brand-sub">Initialize instance</div>
          </div>
        </div>
        <h2 class="auth-title">Create administrator</h2>
        <p class="auth-sub">This account owns the Phoenix instance.</p>

        <form class="auth-form" @submit.prevent="submit">
          <div v-if="error" class="auth-error">{{ error }}</div>
          <div class="field">
            <label class="label" for="username">Username</label>
            <input id="username" v-model="username" class="input" autocomplete="username" placeholder="admin" />
          </div>
          <div class="field">
            <label class="label" for="password">Password</label>
            <input id="password" v-model="password" class="input" type="password" autocomplete="new-password" placeholder="At least 8 characters" />
          </div>
          <div class="field">
            <label class="label" for="confirm">Confirm password</label>
            <input id="confirm" v-model="confirm" class="input" type="password" autocomplete="new-password" placeholder="Repeat password" />
          </div>
          <button class="btn btn-primary" type="submit" :disabled="loading" style="margin-top: 4px">
            <span v-if="loading" class="spinner"></span>
            <Icon v-else name="shield" :size="16" />
            {{ loading ? 'Creating…' : 'Create instance' }}
          </button>
        </form>
        <p class="auth-note">
          The enrollment key for agents is generated automatically and shown under Settings → Deployment.
        </p>
      </div>
    </section>
  </div>
</template>
