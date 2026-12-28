<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue'
import Icon from '../components/Icon.vue'
import ToolTabs from '../components/ToolTabs.vue'
import { api } from '../api'
import { toast } from '../toast'
import { isAdmin } from '../session'
import { findToolById } from '../tools'

const toolTabs = findToolById('tool5')?.tabs || []
const admin = computed(() => isAdmin())
const loading = ref(true)
const saving = ref(false)
const testing = ref(false)

const form = reactive({
  telegram_enabled: 'false',
  telegram_bot_token: '',
  telegram_chat_id: '',
  telegram_min_severity: 'warning',
  alert_cooldown_secs: '600',
})

const telegramOn = computed(() => form.telegram_enabled === 'true')

async function load() {
  if (!admin.value) {
    loading.value = false
    return
  }
  loading.value = true
  try {
    const data = await api<Record<string, any>>('/settings')
    for (const key of Object.keys(form) as Array<keyof typeof form>) {
      if (data[key] !== undefined && data[key] !== null) form[key] = String(data[key])
    }
  } catch (e: any) {
    toast(e?.message || 'Failed to load channels', 'error')
  } finally {
    loading.value = false
  }
}

async function save() {
  saving.value = true
  try {
    await api('/settings', { method: 'PATCH', body: { ...form } })
    toast('Channel settings saved')
  } catch (e: any) {
    toast(e?.message || 'Failed to save channel settings', 'error')
  } finally {
    saving.value = false
  }
}

function toggleTelegram() {
  form.telegram_enabled = telegramOn.value ? 'false' : 'true'
}

async function testTelegram() {
  testing.value = true
  try {
    await api('/settings/telegram/test', {
      method: 'POST',
      body: { bot_token: form.telegram_bot_token, chat_id: form.telegram_chat_id },
    })
    toast('Telegram test message sent')
  } catch (e: any) {
    toast(e?.message || 'Telegram test failed', 'error')
  } finally {
    testing.value = false
  }
}

onMounted(load)
</script>

<template>
  <div>
    <div class="page-head">
      <div>
        <h1 class="page-title">Alert Channels</h1>
        <p class="page-sub">Configure where active alerts are delivered.</p>
      </div>
    </div>

    <ToolTabs :tabs="toolTabs" />

    <div v-if="!admin" class="card">
      <div class="empty">Administrator access is required to manage notification channels.</div>
    </div>

    <div v-else-if="loading" class="loading-page"><span class="spinner" style="width: 24px; height: 24px"></span> Loading channels…</div>

    <div v-else class="grid cols-3">
      <div class="card span-2">
        <div class="card-head">
          <div>
            <h3 class="card-title">Telegram</h3>
            <p class="card-sub">Send instant alert messages to a Telegram bot chat or group</p>
          </div>
          <div class="card-actions">
            <span class="badge" :class="telegramOn ? 'badge-good' : 'badge-neutral'">{{ telegramOn ? 'enabled' : 'disabled' }}</span>
            <button class="switch" :class="{ on: telegramOn }" aria-label="Toggle Telegram" @click="toggleTelegram"></button>
          </div>
        </div>
        <div class="card-body form-grid">
          <div class="form-row">
            <div class="field">
              <label class="label">Minimum severity</label>
              <select v-model="form.telegram_min_severity" class="select">
                <option value="info">Info</option>
                <option value="warning">Warning</option>
                <option value="error">Error</option>
                <option value="critical">Critical</option>
                <option value="security">Security</option>
              </select>
            </div>
            <div class="field">
              <label class="label">Default cooldown (seconds)</label>
              <input v-model="form.alert_cooldown_secs" class="input" type="number" min="10" max="86400" />
            </div>
          </div>
          <div class="field">
            <label class="label">Bot token</label>
            <input v-model="form.telegram_bot_token" class="input mono" placeholder="123456789:AA…" autocomplete="off" />
          </div>
          <div class="field">
            <label class="label">Chat ID</label>
            <input v-model="form.telegram_chat_id" class="input mono" placeholder="-1001234567890" />
          </div>
          <div class="between" style="margin-top: 4px">
            <button class="btn" :disabled="testing" @click="testTelegram">
              <span v-if="testing" class="spinner"></span>
              <Icon v-else name="send" :size="15" /> Send test
            </button>
            <button class="btn btn-primary" :disabled="saving" @click="save">
              {{ saving ? 'Saving…' : 'Save channel' }}
            </button>
          </div>
        </div>
      </div>

      <div class="card">
        <div class="card-head">
          <div>
            <h3 class="card-title">Future Channels</h3>
            <p class="card-sub">Extensible alert destinations</p>
          </div>
        </div>
        <div class="card-body">
          <div class="legend-list">
            <div class="legend-row"><span>Webhook (HTTP JSON)</span><span class="badge badge-neutral" style="margin-left: auto">planned</span></div>
            <div class="legend-row"><span>Email (SMTP)</span><span class="badge badge-neutral" style="margin-left: auto">planned</span></div>
            <div class="legend-row"><span>Slack / Discord</span><span class="badge badge-neutral" style="margin-left: auto">planned</span></div>
          </div>
          <div class="divider"></div>
          <p class="auth-note" style="margin: 0">
            Per-rule notification toggles live under <strong>Rules &amp; Controls</strong> so you can choose exactly which rules notify external channels.
          </p>
        </div>
      </div>
    </div>
  </div>
</template>
