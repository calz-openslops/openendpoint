<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue'
import Icon from '../components/Icon.vue'
import Modal from '../components/Modal.vue'
import { api, apiUpload } from '../api'
import { toast, copyText } from '../toast'
import { isAdmin, session } from '../session'
import { fmtBytes, relative, initials } from '../utils'
import type { AgentVersion, User } from '../types'

const tab = ref<'general' | 'monitoring' | 'alerts' | 'updates' | 'deployment' | 'users' | 'account'>(
  isAdmin() ? 'general' : 'account',
)
const admin = computed(() => isAdmin())
const loading = ref(true)
const saving = ref(false)
const testing = ref(false)
const versions = ref<AgentVersion[]>([])
const loadingVersions = ref(false)
const uploading = ref(false)
const fileInput = ref<HTMLInputElement | null>(null)
const installOS = ref<'linux' | 'windows'>('linux')
const password = reactive({ current: '', next: '', confirm: '' })

const users = ref<User[]>([])
const loadingUsers = ref(false)
const showUser = ref(false)
const editingUser = ref<User | null>(null)
const savingUser = ref(false)
const userForm = reactive({ username: '', password: '', role: 'normal', disabled: false })

const form = reactive<Record<string, string>>({
  site_name: 'openendpoint',
  currency: 'USD',
  electricity_rate: '0.87',
  retention_days: '90',
  alert_cooldown_secs: '600',
  agent_interval_secs: '10',
  agent_log_interval_secs: '60',
  default_cpu_tdp_w: '125',
  default_gpu_tdp_w: '250',
  default_system_base_w: '45',
  log_tail_lines: '400',
  collect_security_logs: 'true',
  collect_error_logs: 'true',
  fps_file: '',
  telegram_enabled: 'false',
  telegram_bot_token: '',
  telegram_chat_id: '',
  telegram_min_severity: 'warning',
  enrollment_key: '',
  version: '0.1.0',
})

const upload = reactive({
  version: '0.1.0',
  platform: 'linux',
  arch: 'x86_64',
  notes: '',
  is_latest: true,
})

const origin = computed(() => window.location.origin)
const enrollmentKey = computed(() => form.enrollment_key || '<enrollment-key>')

const installCommand = computed(() => {
  if (installOS.value === 'windows') {
    return `Invoke-WebRequest "${origin.value}/download/OpenEndpoint-Agent-Setup.exe" -OutFile "$env:TEMP\\OpenEndpoint-Setup.exe"\nStart-Process "$env:TEMP\\OpenEndpoint-Setup.exe" -ArgumentList '--server "${origin.value}" --key "${enrollmentKey.value}"' -Verb RunAs`
  }
  return `curl -fsSL ${origin.value}/download/install.sh | sudo sh -s -- --server ${origin.value} --key ${enrollmentKey.value}`
})

const enabled = computed(() => form.telegram_enabled === 'true')

async function load() {
  loading.value = true
  try {
    const data = await api<Record<string, any>>('/settings')
    for (const key of Object.keys(form)) {
      if (data[key] !== undefined && data[key] !== null) form[key] = String(data[key])
    }
  } catch (e: any) {
    toast(e?.message || 'Failed to load settings', 'error')
  } finally {
    loading.value = false
  }
}

async function save(keys: string[], message = 'Settings saved') {
  saving.value = true
  try {
    const body: Record<string, string> = {}
    for (const key of keys) body[key] = form[key]
    await api('/settings', { method: 'PATCH', body })
    toast(message)
  } catch (e: any) {
    toast(e?.message || 'Failed to save settings', 'error')
  } finally {
    saving.value = false
  }
}

async function testTelegram() {
  testing.value = true
  try {
    await api('/settings/telegram/test', {
      method: 'POST',
      body: { bot_token: form.telegram_bot_token, chat_id: form.telegram_chat_id },
    })
    toast('Telegram test sent successfully')
  } catch (e: any) {
    toast(e?.message || 'Telegram test failed', 'error')
  } finally {
    testing.value = false
  }
}

async function rotateKey() {
  if (!confirm('Rotate the enrollment key? New agents will need the new key. Existing agents stay connected.')) return
  try {
    const data = await api<{ enrollment_key: string }>('/settings/enrollment-key/rotate', { method: 'POST' })
    form.enrollment_key = data.enrollment_key
    toast('Enrollment key rotated')
  } catch (e: any) {
    toast(e?.message || 'Rotation failed', 'error')
  }
}

async function loadVersions() {
  loadingVersions.value = true
  try {
    const data = await api<{ versions: AgentVersion[] }>('/versions')
    versions.value = data.versions
  } catch (e: any) {
    toast(e?.message || 'Failed to load agent builds', 'error')
  } finally {
    loadingVersions.value = false
  }
}

async function submitUpload() {
  const file = fileInput.value?.files?.[0]
  if (!file) {
    toast('Choose an agent binary first', 'error')
    return
  }
  const data = new FormData()
  data.set('file', file)
  data.set('version', upload.version)
  data.set('platform', upload.platform)
  data.set('arch', upload.arch)
  data.set('notes', upload.notes)
  data.set('is_latest', upload.is_latest ? 'true' : 'false')
  uploading.value = true
  try {
    await apiUpload('/versions', data)
    toast('Agent build uploaded')
    if (fileInput.value) fileInput.value.value = ''
    upload.notes = ''
    loadVersions()
  } catch (e: any) {
    toast(e?.message || 'Upload failed', 'error')
  } finally {
    uploading.value = false
  }
}

async function deleteVersion(version: AgentVersion) {
  if (!confirm(`Delete ${version.filename}?`)) return
  try {
    await api(`/versions/${version.id}`, { method: 'DELETE' })
    toast('Build deleted')
    loadVersions()
  } catch (e: any) {
    toast(e?.message || 'Delete failed', 'error')
  }
}

async function changePassword() {
  if (password.next.length < 8) {
    toast('New password must be at least 8 characters', 'error')
    return
  }
  if (password.next !== password.confirm) {
    toast('Passwords do not match', 'error')
    return
  }
  try {
    await api('/auth/password', {
      method: 'POST',
      body: { current_password: password.current, new_password: password.next },
    })
    toast('Password changed')
    password.current = ''
    password.next = ''
    password.confirm = ''
  } catch (e: any) {
    toast(e?.message || 'Password change failed', 'error')
  }
}

async function loadUsers() {
  if (!admin.value) return
  loadingUsers.value = true
  try {
    const data = await api<{ users: User[] }>('/users')
    users.value = data.users
  } catch (e: any) {
    toast(e?.message || 'Failed to load users', 'error')
  } finally {
    loadingUsers.value = false
  }
}

function openNewUser() {
  editingUser.value = null
  userForm.username = ''
  userForm.password = ''
  userForm.role = 'normal'
  userForm.disabled = false
  showUser.value = true
}

function openEditUser(user: User) {
  editingUser.value = user
  userForm.username = user.username
  userForm.password = ''
  userForm.role = user.role
  userForm.disabled = user.disabled
  showUser.value = true
}

async function saveUser() {
  if (!admin.value) return
  savingUser.value = true
  try {
    if (editingUser.value) {
      const body: Record<string, any> = {
        role: userForm.role,
        disabled: userForm.disabled,
      }
      if (userForm.password) body.password = userForm.password
      await api(`/users/${editingUser.value.id}`, { method: 'PATCH', body })
      toast('User updated')
    } else {
      if (!userForm.username.trim() || userForm.password.length < 8) {
        toast('Username and a password of at least 8 characters are required', 'error')
        return
      }
      await api('/users', {
        method: 'POST',
        body: {
          username: userForm.username.trim(),
          password: userForm.password,
          role: userForm.role,
        },
      })
      toast('User created')
    }
    showUser.value = false
    loadUsers()
  } catch (e: any) {
    toast(e?.message || 'Failed to save user', 'error')
  } finally {
    savingUser.value = false
  }
}

async function toggleUser(user: User) {
  if (!admin.value) return
  try {
    await api(`/users/${user.id}`, { method: 'PATCH', body: { disabled: !user.disabled } })
    toast(user.disabled ? 'Account enabled' : 'Account suspended')
    loadUsers()
  } catch (e: any) {
    toast(e?.message || 'Update failed', 'error')
  }
}

async function deleteUser(user: User) {
  if (!admin.value) return
  if (!confirm(`Delete user "${user.username}"? Their sessions stop working immediately.`)) return
  try {
    await api(`/users/${user.id}`, { method: 'DELETE' })
    toast('User deleted')
    loadUsers()
  } catch (e: any) {
    toast(e?.message || 'Delete failed', 'error')
  }
}

function roleLabel(role: string) {
  if (role === 'admin') return 'Administrator'
  if (role === 'normal' || role === 'operator') return 'Operator'
  return 'Guest'
}

onMounted(() => {
  if (admin.value) {
    load()
    loadVersions()
    loadUsers()
  } else {
    loading.value = false
  }
})
</script>

<template>
  <div>
    <div class="page-head">
      <div>
        <h1 class="page-title">Settings</h1>
        <p class="page-sub">Platform configuration, monitoring defaults, integrations, agent builds and deployment.</p>
      </div>
      <div class="page-actions">
        <button class="btn" @click="admin ? load() : undefined"><Icon name="refresh" :size="15" /> Reload</button>
        <button v-if="admin" class="btn btn-primary" :disabled="saving" @click="save(Object.keys(form).filter((k) => !['enrollment_key', 'version', 'telegram_bot_token'].includes(k)))">{{ saving ? 'Saving…' : 'Save all settings' }}</button>
      </div>
    </div>

    <div class="tabs">
      <template v-if="admin">
        <button class="tab" :class="{ active: tab === 'general' }" @click="tab = 'general'">General</button>
        <button class="tab" :class="{ active: tab === 'monitoring' }" @click="tab = 'monitoring'">Monitoring</button>
        <button class="tab" :class="{ active: tab === 'alerts' }" @click="tab = 'alerts'">Alerts &amp; Telegram</button>
        <button class="tab" :class="{ active: tab === 'updates' }" @click="tab = 'updates'">Agent updates</button>
        <button class="tab" :class="{ active: tab === 'deployment' }" @click="tab = 'deployment'">Deployment</button>
        <button class="tab" :class="{ active: tab === 'users' }" @click="tab = 'users'">Users</button>
      </template>
      <button class="tab" :class="{ active: tab === 'account' }" @click="tab = 'account'">Account</button>
    </div>

    <div v-if="loading" class="loading-page"><span class="spinner" style="width: 26px; height: 26px"></span> Loading settings…</div>

    <template v-else>
      <div v-if="tab === 'general'" class="grid cols-3">
        <div class="card span-2">
          <div class="card-head"><div><h3 class="card-title">Instance</h3><p class="card-sub">Branding and energy cost configuration</p></div></div>
          <div class="card-body form-grid">
            <div class="form-row">
              <div class="field"><label class="label">Site name</label><input v-model="form.site_name" class="input" /></div>
              <div class="field"><label class="label">Currency</label><select v-model="form.currency" class="select"><option value="USD">USD — US dollar</option><option value="EUR">EUR — Euro</option><option value="GBP">GBP — Pound sterling</option><option value="JPY">JPY — Yen</option><option value="CAD">CAD — Canadian dollar</option><option value="AUD">AUD — Australian dollar</option></select></div>
            </div>
            <div class="form-row">
              <div class="field"><label class="label">Electricity rate ({{ form.currency }} per kWh)</label><input v-model="form.electricity_rate" class="input" type="number" step="0.0001" min="0" /><div class="faint" style="font-size: 11px">Applied to every dashboard and report cost calculation.</div></div>
              <div class="field"><label class="label">Metric retention (days)</label><input v-model="form.retention_days" class="input" type="number" min="1" max="3650" /><div class="faint" style="font-size: 11px">Older metrics and logs are deleted automatically.</div></div>
            </div>
            <div class="field"><label class="label">Default alert cooldown (seconds)</label><input v-model="form.alert_cooldown_secs" class="input" type="number" min="10" max="86400" /><div class="faint" style="font-size: 11px">Baseline for new rules; each rule can override it.</div></div>
            <div class="inline between" style="margin-top: 6px"><span class="faint" style="font-size: 12px">Server version v{{ form.version }}</span><button class="btn btn-primary" :disabled="saving" @click="save(['site_name', 'currency', 'electricity_rate', 'retention_days', 'alert_cooldown_secs'])">Save general</button></div>
          </div>
        </div>
        <div class="card">
          <div class="card-head"><div><h3 class="card-title">Cost preview</h3><p class="card-sub">At the configured rate</p></div></div>
          <div class="card-body">
            <div class="legend-list">
              <div class="legend-row"><span>100 Wh</span><strong>{{ (Number(form.electricity_rate) * 0.1).toFixed(3) }} {{ form.currency }}</strong></div>
              <div class="legend-row"><span>1 kWh</span><strong>{{ (Number(form.electricity_rate) * 1).toFixed(2) }} {{ form.currency }}</strong></div>
              <div class="legend-row"><span>10 kWh</span><strong>{{ (Number(form.electricity_rate) * 10).toFixed(2) }} {{ form.currency }}</strong></div>
              <div class="legend-row"><span>100 kWh</span><strong>{{ (Number(form.electricity_rate) * 100).toFixed(2) }} {{ form.currency }}</strong></div>
              <div class="legend-row"><span>1 MWh</span><strong>{{ (Number(form.electricity_rate) * 1000).toFixed(2) }} {{ form.currency }}</strong></div>
            </div>
            <div class="divider"></div>
            <p class="auth-note">Example: at 0.87 per kWh, a 250 W machine running continuously for 30 days consumes 180 kWh and costs {{ (Number(form.electricity_rate) * 180).toFixed(2) }} {{ form.currency }}.</p>
          </div>
        </div>
      </div>

      <div v-else-if="tab === 'monitoring'" class="grid cols-3">
        <div class="card span-2">
          <div class="card-head"><div><h3 class="card-title">Agent collection defaults</h3><p class="card-sub">Pushed to agents on every check-in; changes take effect without reinstall.</p></div></div>
          <div class="card-body form-grid">
            <div class="form-row">
              <div class="field"><label class="label">Metrics interval (seconds)</label><input v-model="form.agent_interval_secs" class="input" type="number" min="2" max="3600" /><div class="faint" style="font-size: 11px">Default 10 s. Lower means more data and more disk.</div></div>
              <div class="field"><label class="label">Log collection interval (seconds)</label><input v-model="form.agent_log_interval_secs" class="input" type="number" min="10" max="3600" /></div>
            </div>
            <div class="form-row-3">
              <div class="field"><label class="label">CPU TDP (W)</label><input v-model="form.default_cpu_tdp_w" class="input" type="number" step="0.1" /><div class="faint" style="font-size: 11px">Fallback estimate when RAPL is absent.</div></div>
              <div class="field"><label class="label">GPU TDP (W)</label><input v-model="form.default_gpu_tdp_w" class="input" type="number" step="0.1" /><div class="faint" style="font-size: 11px">Fallback when no GPU power sensor.</div></div>
              <div class="field"><label class="label">System base (W)</label><input v-model="form.default_system_base_w" class="input" type="number" step="0.1" /><div class="faint" style="font-size: 11px">Motherboard, RAM, disks, fans.</div></div>
            </div>
            <div class="form-row">
              <div class="field"><label class="label">Log tail lines on install</label><input v-model="form.log_tail_lines" class="input" type="number" min="50" max="5000" /></div>
              <div class="field"><label class="label">FPS overlay file</label><input v-model="form.fps_file" class="input" placeholder="C:\ProgramData\OpenEndpoint\fps.json or /var/lib/openendpoint/fps.json" /><div class="faint" style="font-size: 11px">JSON with avg, max, low1 — written by RTSS, PresentMon or a custom overlay.</div></div>
            </div>
            <div class="form-row">
              <div class="field"><label class="label">Collect security logs</label><select v-model="form.collect_security_logs" class="select"><option value="true">Enabled</option><option value="false">Disabled</option></select></div>
              <div class="field"><label class="label">Collect error logs</label><select v-model="form.collect_error_logs" class="select"><option value="true">Enabled</option><option value="false">Disabled</option></select></div>
            </div>
            <div class="inline between" style="margin-top: 6px"><span class="faint" style="font-size: 12px">Agents apply these values on their next ingest.</span><button class="btn btn-primary" :disabled="saving" @click="save(['agent_interval_secs', 'agent_log_interval_secs', 'default_cpu_tdp_w', 'default_gpu_tdp_w', 'default_system_base_w', 'log_tail_lines', 'fps_file', 'collect_security_logs', 'collect_error_logs'], 'Monitoring defaults saved')">Save monitoring</button></div>
          </div>
        </div>
        <div class="card">
          <div class="card-head"><div><h3 class="card-title">Power sources</h3><p class="card-sub">How OpenEndpoint measures wattage</p></div></div>
          <div class="card-body">
            <div class="legend-list">
              <div class="legend-row"><span class="badge badge-good">RAPL</span><strong>Intel / AMD CPU</strong></div>
              <div class="legend-row"><span class="badge badge-good">nvidia-smi</span><strong>NVIDIA GPU</strong></div>
              <div class="legend-row"><span class="badge badge-good">sysfs</span><strong>AMD GPU</strong></div>
              <div class="legend-row"><span class="badge badge-neutral">estimate</span><strong>TDP fallback</strong></div>
            </div>
            <p class="auth-note mt">Linux RAPL requires the service to run as root. On Windows, install NVIDIA drivers so <code>nvidia-smi</code> is on PATH. Estimates use the values on the left and are labelled in each sample.</p>
          </div>
        </div>
      </div>

      <div v-else-if="tab === 'alerts'" class="grid cols-3">
        <div class="card span-2">
          <div class="card-head"><div><h3 class="card-title">Telegram integration</h3><p class="card-sub">Instant push notifications for threshold breaches and security events.</p></div><div class="card-actions"><span class="badge" :class="enabled ? 'badge-good' : 'badge-neutral'">{{ enabled ? 'enabled' : 'disabled' }}</span></div></div>
          <div class="card-body form-grid">
            <div class="form-row">
              <div class="field"><label class="label">Integration</label><select v-model="form.telegram_enabled" class="select"><option value="true">Enabled</option><option value="false">Disabled</option></select></div>
              <div class="field"><label class="label">Minimum severity</label><select v-model="form.telegram_min_severity" class="select"><option value="info">Info</option><option value="warning">Warning</option><option value="error">Error</option><option value="critical">Critical</option><option value="security">Security</option></select></div>
            </div>
            <div class="field"><label class="label">Bot token</label><input v-model="form.telegram_bot_token" class="input mono" placeholder="123456789:AA…" autocomplete="off" /><div class="faint" style="font-size: 11px">Create a bot with @BotFather. Tokens are stored server-side and masked in this UI.</div></div>
            <div class="field"><label class="label">Chat ID</label><input v-model="form.telegram_chat_id" class="input mono" placeholder="-1001234567890" /><div class="faint" style="font-size: 11px">Send a message to the bot, then read <code>getUpdates</code> to find the chat id.</div></div>
            <div class="inline between" style="margin-top: 6px">
              <button class="btn" :disabled="testing" @click="testTelegram"><span v-if="testing" class="spinner"></span><Icon v-else name="send" :size="15" /> Send test message</button>
              <button class="btn btn-primary" :disabled="saving" @click="save(['telegram_enabled', 'telegram_bot_token', 'telegram_chat_id', 'telegram_min_severity'], 'Telegram settings saved')">Save Telegram</button>
            </div>
          </div>
        </div>
        <div class="card">
          <div class="card-head"><div><h3 class="card-title">Notification policy</h3><p class="card-sub">Per-rule delivery</p></div></div>
          <div class="card-body">
            <p class="auth-note" style="margin-top: 0">Manage all alert rules, per-tool toggles, global pause switch, and channels directly in <strong>Tool 5 · Alerting</strong>.</p>
            <div class="divider"></div>
            <div class="kv">
              <dt>Default cooldown</dt><dd>{{ form.alert_cooldown_secs }} s</dd>
              <dt>Security rule</dt><dd>Suspicious log heuristic</dd>
              <dt>Offline rule</dt><dd>Silence threshold</dd>
            </div>
            <div class="divider"></div>
            <p class="auth-note">Telegram failures are logged in <code>notification_log</code> and never block ingestion.</p>
          </div>
        </div>
      </div>

      <div v-else-if="tab === 'updates'" class="grid cols-3">
        <div class="card">
          <div class="card-head"><div><h3 class="card-title">Publish a build</h3><p class="card-sub">Agents download, verify SHA-256 and self-update.</p></div></div>
          <div class="card-body form-grid">
            <div class="form-row">
              <div class="field"><label class="label">Version</label><input v-model="upload.version" class="input" placeholder="0.2.0" /></div>
              <div class="field"><label class="label">Platform</label><select v-model="upload.platform" class="select"><option value="linux">Linux</option><option value="windows">Windows</option></select></div>
            </div>
            <div class="field"><label class="label">Architecture</label><input v-model="upload.arch" class="input" placeholder="x86_64" /></div>
            <div class="field"><label class="label">Notes</label><textarea v-model="upload.notes" class="input" rows="3" placeholder="What changed in this build…"></textarea></div>
            <div class="field"><label class="label">Agent binary</label><input ref="fileInput" type="file" class="input" /></div>
            <label class="check"><input v-model="upload.is_latest" type="checkbox" /> Mark as latest for this platform/arch</label>
            <button class="btn btn-primary" :disabled="uploading" @click="submitUpload"><span v-if="uploading" class="spinner"></span><Icon v-else name="upload" :size="15" /> Upload build</button>
          </div>
        </div>
        <div class="card span-2 flush">
          <div class="card-head" style="padding-bottom: 12px"><div><h3 class="card-title">Published builds</h3><p class="card-sub">Newer semver is offered automatically; use Push update to force a reinstall.</p></div><div class="card-actions"><button class="btn btn-sm" @click="loadVersions"><Icon name="refresh" :size="14" /> Refresh</button></div></div>
          <div class="table-wrap">
            <table class="data">
              <thead><tr><th>Version</th><th>Platform</th><th>File</th><th>Size</th><th>Latest</th><th>Uploaded</th><th></th></tr></thead>
              <tbody>
                <tr v-if="loadingVersions"><td colspan="7"><div class="empty"><span class="spinner"></span> Loading…</div></td></tr>
                <tr v-else-if="!versions.length"><td colspan="7"><div class="empty"><Icon name="upload" /> No agent builds uploaded yet.</div></td></tr>
                <tr v-for="v in versions" :key="v.id">
                  <td class="mono" style="font-weight: 700">v{{ v.version }}</td>
                  <td><span class="badge badge-neutral">{{ v.platform }} / {{ v.arch }}</span></td>
                  <td class="mono faint" style="font-size: 11px">{{ v.filename }}</td>
                  <td class="num">{{ fmtBytes(v.size) }}</td>
                  <td><span class="badge" :class="v.is_latest ? 'badge-good' : 'badge-neutral'">{{ v.is_latest ? 'latest' : 'archived' }}</span></td>
                  <td class="nowrap faint" style="font-size: 11px">{{ relative(v.created_at) }}</td>
                  <td><div class="cell-actions"><button class="btn btn-icon btn-sm" title="Copy checksum" @click="copyText(v.sha256)"><Icon name="copy" :size="13" /></button><button class="btn btn-icon btn-sm btn-danger" title="Delete" @click="deleteVersion(v)"><Icon name="trash" :size="13" /></button></div></td>
                </tr>
              </tbody>
            </table>
          </div>
        </div>
      </div>

      <div v-else-if="tab === 'deployment'" class="grid cols-3">
        <div class="card span-2">
          <div class="card-head"><div><h3 class="card-title">Enroll a new agent</h3><p class="card-sub">The one-time enrollment key authorizes a machine to join the fleet.</p></div></div>
          <div class="card-body">
            <div class="field mb">
              <label class="label">Enrollment key</label>
              <div class="inline">
                <input class="input mono" :value="form.enrollment_key" readonly />
                <button class="btn btn-icon" title="Copy key" @click="copyText(form.enrollment_key)"><Icon name="copy" :size="15" /></button>
                <button class="btn" @click="rotateKey"><Icon name="refresh" :size="15" /> Rotate</button>
              </div>
            </div>
            <div class="range-pills mb">
              <button class="range-pill" :class="{ active: installOS === 'linux' }" @click="installOS = 'linux'">Linux</button>
              <button class="range-pill" :class="{ active: installOS === 'windows' }" @click="installOS = 'windows'">Windows</button>
            </div>
            <div class="code-block">{{ installCommand }}<button class="copy-btn" @click="copyText(installCommand)"><Icon name="copy" :size="14" /></button></div>
            <div class="grid cols-2 mt">
              <div class="mini-stat"><div class="k">Linux installer</div><div class="mono" style="font-size: 11px; word-break: break-all">{{ origin }}/download/install.sh</div></div>
              <div class="mini-stat"><div class="k">Windows installer</div><div class="mono" style="font-size: 11px; word-break: break-all">{{ origin }}/download/OpenEndpoint-Agent-Setup.exe</div></div>
              <div class="mini-stat"><div class="k">Debian package</div><div class="mono" style="font-size: 11px; word-break: break-all">{{ origin }}/download/openendpoint-agent.deb</div></div>
              <div class="mini-stat"><div class="k">RPM package</div><div class="mono" style="font-size: 11px; word-break: break-all">{{ origin }}/download/openendpoint-agent.rpm</div></div>
            </div>
          </div>
        </div>
        <div class="card">
          <div class="card-head"><div><h3 class="card-title">Fleet operations</h3><p class="card-sub">Zero-reinstall updates</p></div></div>
          <div class="card-body">
            <ol style="padding-left: 18px; margin: 0; color: var(--muted); font-size: 12.5px; line-height: 1.9">
              <li>Upload a new agent binary under <strong>Agent updates</strong>.</li>
              <li>Mark it latest — agents pick it up on the next check-in.</li>
              <li>Use <strong>Push update</strong> on an agent to force it immediately.</li>
              <li>Agents verify SHA-256, switch the binary and restart themselves.</li>
              <li>The update result is reported back and shown in the audit log.</li>
            </ol>
            <div class="divider"></div>
            <p class="auth-note">Rotation invalidates the old enrollment key for <em>new</em> machines only. Existing agent keys are unaffected.</p>
          </div>
        </div>
      </div>

      <div v-else-if="tab === 'users'" class="grid cols-4">
        <div class="card span-3 flush">
          <div class="card-head" style="padding-bottom: 12px">
            <div><h3 class="card-title">Users</h3><p class="card-sub">Administrators configure the instance, operators triage alerts, guests can only read.</p></div>
            <div class="card-actions"><button class="btn btn-sm btn-primary" @click="openNewUser"><Icon name="plus" :size="14" /> Add user</button></div>
          </div>
          <div class="table-wrap">
            <table class="data">
              <thead><tr><th>User</th><th>Role</th><th>Status</th><th>Created</th><th>Last sign-in</th><th></th></tr></thead>
              <tbody>
                <tr v-if="loadingUsers"><td colspan="6"><div class="empty"><span class="spinner"></span> Loading users…</div></td></tr>
                <tr v-else-if="!users.length"><td colspan="6"><div class="empty"><Icon name="user" /> No users yet.</div></td></tr>
                <tr v-for="u in users" :key="u.id">
                  <td>
                    <div class="inline" style="gap: 9px">
                      <span class="agent-avatar" style="width: 26px; height: 26px; font-size: 10px">{{ initials(u.username) }}</span>
                      <div><div class="cell-main">{{ u.username }}</div><div class="cell-sub">{{ u.id === session.user?.id ? 'you' : roleLabel(u.role) }}</div></div>
                    </div>
                  </td>
                  <td><span class="badge" :class="u.role === 'admin' ? 'badge-good' : u.role === 'guest' ? 'badge-neutral' : 'badge-warning'">{{ roleLabel(u.role) }}</span></td>
                  <td><span class="badge" :class="u.disabled ? 'badge-critical' : 'badge-good'">{{ u.disabled ? 'suspended' : 'active' }}</span></td>
                  <td class="faint nowrap" style="font-size: 11px">{{ relative(u.created_at) }}</td>
                  <td class="faint nowrap" style="font-size: 11px">{{ u.last_login ? relative(u.last_login) : 'never' }}</td>
                  <td><div class="cell-actions">
                    <button class="btn btn-icon btn-sm" title="Edit user" @click="openEditUser(u)"><Icon name="edit" :size="13" /></button>
                    <button class="btn btn-icon btn-sm" :title="u.disabled ? 'Enable account' : 'Suspend account'" @click="toggleUser(u)"><Icon :name="u.disabled ? 'check' : 'lock'" :size="13" /></button>
                    <button v-if="u.id !== session.user?.id" class="btn btn-icon btn-sm btn-danger" title="Delete user" @click="deleteUser(u)"><Icon name="trash" :size="13" /></button>
                  </div></td>
                </tr>
              </tbody>
            </table>
          </div>
        </div>
        <div class="card">
          <div class="card-head"><div><h3 class="card-title">Role guide</h3><p class="card-sub">Least privilege</p></div></div>
          <div class="card-body">
            <div class="legend-list">
              <div class="legend-row"><span class="badge badge-good">Admin</span><strong>Full control</strong></div>
              <div class="legend-row"><span class="badge badge-warning">Operator</span><strong>Triage + agent notes</strong></div>
              <div class="legend-row"><span class="badge badge-neutral">Guest</span><strong>Read-only</strong></div>
            </div>
            <div class="divider"></div>
            <p class="auth-note" style="margin: 0">Administrators manage settings, detection rules, agent updates, enrollment and users. Operators can acknowledge and resolve alerts with notes. Guests can view dashboards, logs and reports.</p>
          </div>
        </div>
      </div>

      <div v-else class="grid cols-3">
        <div class="card">
          <div class="card-head"><div><h3 class="card-title">Your profile</h3><p class="card-sub">Signed-in account</p></div></div>
          <div class="card-body">
            <div class="inline" style="gap: 12px; margin-bottom: 14px">
              <div class="avatar" style="width: 44px; height: 44px; font-size: 15px">{{ initials(session.user?.username || 'O') }}</div>
              <div>
                <div style="font-size: 15px; font-weight: 700; color: var(--text)">{{ session.user?.username || 'operator' }}</div>
                <span class="badge" :class="session.user?.role === 'admin' ? 'badge-good' : session.user?.role === 'guest' ? 'badge-neutral' : 'badge-warning'">{{ roleLabel(session.user?.role || 'guest') }}</span>
              </div>
            </div>
            <div class="kv">
              <dt>Access</dt><dd>{{ roleLabel(session.user?.role || 'guest') }}</dd>
              <dt>Session</dt><dd>7 day JWT</dd>
              <dt>Password</dt><dd>Argon2 hash</dd>
            </div>
            <p class="auth-note mt" style="margin-bottom: 0">{{ admin ? 'You can manage users, settings, rules and agent builds.' : 'Ask an administrator if you need more access.' }}</p>
          </div>
        </div>
        <div class="card">
          <div class="card-head"><div><h3 class="card-title">Change password</h3><p class="card-sub">Argon2 hashed; sessions remain valid for 7 days.</p></div></div>
          <div class="card-body form-grid">
            <div class="field"><label class="label">Current password</label><input v-model="password.current" class="input" type="password" autocomplete="current-password" /></div>
            <div class="form-row">
              <div class="field"><label class="label">New password</label><input v-model="password.next" class="input" type="password" autocomplete="new-password" /></div>
              <div class="field"><label class="label">Confirm</label><input v-model="password.confirm" class="input" type="password" autocomplete="new-password" /></div>
            </div>
            <button class="btn btn-primary" @click="changePassword">Update password</button>
          </div>
        </div>
        <div class="card">
          <div class="card-head"><div><h3 class="card-title">Security notes</h3><p class="card-sub">Operational guidance</p></div></div>
          <div class="card-body">
            <div class="legend-list">
              <div class="legend-row"><span class="badge badge-good">JWT</span><strong>7 day sessions</strong></div>
              <div class="legend-row"><span class="badge badge-good">Argon2</span><strong>password hashing</strong></div>
              <div class="legend-row"><span class="badge badge-good">SHA-256</span><strong>agent key hashes</strong></div>
              <div class="legend-row"><span class="badge badge-warning">TLS</span><strong>terminate at reverse proxy</strong></div>
            </div>
            <p class="auth-note mt">Run OpenEndpoint behind HTTPS (Caddy, nginx or Traefik) whenever agents traverse untrusted networks. Agents support <code>--insecure</code> only for lab certificates; avoid it in production.</p>
          </div>
        </div>
      </div>
    </template>

    <Modal :open="showUser" :title="editingUser ? 'Edit user' : 'Create user'" :subtitle="editingUser ? editingUser.username : 'Give a teammate access to OpenEndpoint'" width="560px" @close="showUser = false">
      <div class="form-grid">
        <div class="field">
          <label class="label">Username</label>
          <input v-model="userForm.username" class="input" :disabled="Boolean(editingUser)" placeholder="operator-02" autocomplete="off" />
        </div>
        <div class="field">
          <label class="label">{{ editingUser ? 'New password (optional)' : 'Password' }}</label>
          <input v-model="userForm.password" class="input" type="password" autocomplete="new-password" :placeholder="editingUser ? 'Leave blank to keep the current password' : 'At least 8 characters'" />
        </div>
        <div class="field">
          <label class="label">Role</label>
          <select v-model="userForm.role" class="select">
            <option value="admin">Administrator — full control</option>
            <option value="normal">Operator — triage alerts and edit agent notes</option>
            <option value="guest">Guest — read-only dashboards and reports</option>
          </select>
        </div>
        <label v-if="editingUser" class="check"><input v-model="userForm.disabled" type="checkbox" /> Suspend this account</label>
      </div>
      <template #footer>
        <button class="btn" @click="showUser = false">Cancel</button>
        <button class="btn btn-primary" :disabled="savingUser" @click="saveUser">{{ savingUser ? 'Saving…' : editingUser ? 'Save user' : 'Create user' }}</button>
      </template>
    </Modal>
  </div>
</template>
