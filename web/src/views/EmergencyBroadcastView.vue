<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, reactive, ref } from 'vue'
import Icon from '../components/Icon.vue'
import Modal from '../components/Modal.vue'
import ToolTabs from '../components/ToolTabs.vue'
import { api } from '../api'
import { toast } from '../toast'
import { onLive } from '../live'
import { isAdmin } from '../session'
import { findToolById } from '../tools'
import { fmtDateTime, fmtDuration, relative } from '../utils'
import type { Agent } from '../types'

interface EmergencyBroadcast {
  id: string
  preset: string
  title: string
  message: string
  severity: 'emergency' | 'critical' | 'warning'
  scope_type: string
  scope_value: string
  agent_ids: string[]
  fullscreen: boolean
  play_sound: boolean
  lock_input: boolean
  require_ack: boolean
  status: 'active' | 'cleared'
  ack_count: number
  target_count: number
  triggered_by: string
  cleared_by: string | null
  created_at: number
  cleared_at: number | null
}

const PRESETS = [
  {
    key: 'fire',
    label: 'Fire Evacuation',
    tag: 'EMERGENCY',
    severity: 'emergency' as const,
    title: 'FIRE ALERT — EVACUATE IMMEDIATELY',
    message:
      'A fire emergency has been reported in the building. Leave your workstation immediately and evacuate using the nearest emergency exit stairs. Do NOT use elevators. Assemble at the designated safe meeting point.',
  },
  {
    key: 'lockdown',
    label: 'Building Lockdown',
    tag: 'EMERGENCY',
    severity: 'emergency' as const,
    title: 'SECURITY LOCKDOWN — SHELTER IN PLACE',
    message:
      'An active security risk has been detected on premises. Remain indoors, lock or barricade doors, silence phones, stay away from windows, and wait for official All-Clear instructions.',
  },
  {
    key: 'weather',
    label: 'Severe Weather',
    tag: 'CRITICAL',
    severity: 'critical' as const,
    title: 'SEVERE WEATHER ALERT — MOVE TO SHELTER',
    message:
      'Severe weather warning in effect. Move immediately away from windows to the designated interior shelter area until All-Clear is announced.',
  },
  {
    key: 'cyber',
    label: 'Cyber Incident',
    tag: 'CRITICAL',
    severity: 'critical' as const,
    title: 'IT SECURITY NOTICE — STOP WORK IMMEDIATELY',
    message:
      'A critical cybersecurity incident is being contained by IT Security. Do not open emails or attachments, keep your computer powered on, and await instructions from the IT team.',
  },
  {
    key: 'custom',
    label: 'Custom Alert',
    tag: 'CUSTOM',
    severity: 'emergency' as const,
    title: 'URGENT ORGANIZATION ALERT',
    message: 'Please read this urgent notice from management and follow instructions immediately.',
  },
]

const toolTabs = findToolById('tool4')?.tabs || []
const admin = computed(() => isAdmin())

const broadcasts = ref<EmergencyBroadcast[]>([])
const computers = ref<Agent[]>([])
const loading = ref(true)
const showConfirm = ref(false)
const sending = ref(false)
const clearingId = ref('')
let offLive: (() => void) | undefined

const form = reactive({
  preset: 'fire',
  severity: 'emergency' as 'emergency' | 'critical' | 'warning',
  title: PRESETS[0].title,
  message: PRESETS[0].message,
  scope_type: 'all' as 'all' | 'organization' | 'location' | 'department' | 'agents',
  scope_value: '',
  agent_ids: [] as string[],
  fullscreen: true,
  play_sound: true,
  lock_input: false,
  require_ack: true,
})

const activeBroadcasts = computed(() => broadcasts.value.filter((b) => b.status === 'active'))

const organizations = computed(() =>
  Array.from(new Set(computers.value.map((c) => c.organization?.trim()).filter((v): v is string => Boolean(v)))).sort(),
)
const locations = computed(() =>
  Array.from(new Set(computers.value.map((c) => c.location?.trim()).filter((v): v is string => Boolean(v)))).sort(),
)
const departments = computed(() =>
  Array.from(new Set(computers.value.map((c) => c.department?.trim()).filter((v): v is string => Boolean(v)))).sort(),
)

const scopeChoices = computed(() => {
  if (form.scope_type === 'organization') return organizations.value
  if (form.scope_type === 'location') return locations.value
  if (form.scope_type === 'department') return departments.value
  return []
})

const estimatedTargets = computed(() => {
  const enabled = computers.value.filter((c) => !c.disabled)
  if (form.scope_type === 'all') return enabled.length
  if (form.scope_type === 'organization') return enabled.filter((c) => c.organization === form.scope_value).length
  if (form.scope_type === 'location') return enabled.filter((c) => c.location === form.scope_value).length
  if (form.scope_type === 'department') return enabled.filter((c) => c.department === form.scope_value).length
  if (form.scope_type === 'agents') return form.agent_ids.length
  return 0
})

function applyPreset(key: string) {
  const p = PRESETS.find((x) => x.key === key)
  if (!p) return
  form.preset = p.key
  form.severity = p.severity
  form.title = p.title
  form.message = p.message
}

function toggleAgent(id: string) {
  form.agent_ids = form.agent_ids.includes(id)
    ? form.agent_ids.filter((x) => x !== id)
    : [...form.agent_ids, id]
}

async function load() {
  loading.value = true
  try {
    const [em, ag] = await Promise.all([
      api<{ broadcasts: EmergencyBroadcast[] }>('/remote/emergency'),
      api<{ agents: Agent[] }>('/agents'),
    ])
    broadcasts.value = em.broadcasts
    computers.value = ag.agents
  } catch (e: any) {
    toast(e?.message || 'Failed to load emergency broadcasts', 'error')
  } finally {
    loading.value = false
  }
}

function requestTrigger() {
  if (!form.title.trim() || !form.message.trim()) {
    toast('Emergency title and message are required', 'error')
    return
  }
  if (['organization', 'location', 'department'].includes(form.scope_type) && !form.scope_value.trim()) {
    toast(`Select a target ${form.scope_type}`, 'error')
    return
  }
  if (form.scope_type === 'agents' && !form.agent_ids.length) {
    toast('Select at least one computer', 'error')
    return
  }
  showConfirm.value = true
}

async function confirmTrigger() {
  sending.value = true
  try {
    await api('/remote/emergency', {
      method: 'POST',
      body: {
        preset: form.preset,
        severity: form.severity,
        title: form.title.trim(),
        message: form.message.trim(),
        scope_type: form.scope_type,
        scope_value: form.scope_value.trim(),
        agent_ids: form.scope_type === 'agents' ? form.agent_ids : [],
        fullscreen: form.fullscreen,
        play_sound: form.play_sound,
        lock_input: form.lock_input,
        require_ack: form.require_ack,
      },
    })
    showConfirm.value = false
    toast('EMERGENCY BROADCAST ACTIVATED')
    await load()
  } catch (e: any) {
    toast(e?.message || 'Failed to trigger emergency broadcast', 'error')
  } finally {
    sending.value = false
  }
}

async function sendAllClear(b: EmergencyBroadcast) {
  clearingId.value = b.id
  try {
    await api(`/remote/emergency/${b.id}/clear`, { method: 'POST' })
    toast('All Clear sent — endpoint screens released')
    await load()
  } catch (e: any) {
    toast(e?.message || 'Failed to clear broadcast', 'error')
  } finally {
    clearingId.value = ''
  }
}

function scopeLabel(b: EmergencyBroadcast) {
  if (b.scope_type === 'all') return 'All computers'
  if (b.scope_type === 'agents') return `${b.agent_ids?.length || b.target_count} selected`
  return `${b.scope_type}: ${b.scope_value}`
}

onMounted(() => {
  load()
  offLive = onLive((event) => {
    if (['emergency_broadcast', 'emergency_cleared'].includes(event.type)) load()
  })
})

onBeforeUnmount(() => offLive?.())
</script>

<template>
  <div>
    <div class="page-head">
      <div>
        <h1 class="page-title">Emergency Screen Broadcast</h1>
        <p class="page-sub">Instantly take over endpoint screens across a building, location, or the entire organization during fires or emergencies.</p>
      </div>
      <div class="page-actions">
        <button class="btn" @click="load"><Icon name="refresh" :size="15" /> Refresh</button>
      </div>
    </div>

    <ToolTabs :tabs="toolTabs" />

    <!-- Active Emergency Banner(s) -->
    <div v-for="active in activeBroadcasts" :key="active.id" class="emergency-banner mb">
      <div>
        <div class="inline" style="gap: 8px; margin-bottom: 4px">
          <span class="badge" style="background: #ffffff; color: #b91c1c; font-weight: 800">ACTIVE EMERGENCY</span>
          <span style="font-size: 12px; opacity: 0.9">Triggered {{ relative(active.created_at) }} by {{ active.triggered_by }} · {{ scopeLabel(active) }}</span>
        </div>
        <div style="font-size: 18px; font-weight: 800">{{ active.title }}</div>
        <div style="font-size: 13px; opacity: 0.92; margin-top: 3px; max-width: 720px">{{ active.message }}</div>
      </div>
      <div class="inline" style="gap: 10px">
        <div style="text-align: right; font-size: 12px; opacity: 0.95">
          <div><strong>{{ active.target_count }}</strong> target screens</div>
          <div>{{ active.ack_count }} acknowledged</div>
        </div>
        <button
          v-if="admin"
          class="btn"
          style="background: #16a34a; border-color: #15803d; color: #ffffff; font-weight: 700; padding: 10px 16px"
          :disabled="clearingId === active.id"
          @click="sendAllClear(active)"
        >
          <Icon name="check" :size="15" />
          {{ clearingId === active.id ? 'Releasing…' : 'SEND ALL CLEAR' }}
        </button>
      </div>
    </div>

    <!-- Main Control + Live Screen Preview -->
    <div class="grid cols-2 mb">
      <!-- Left: Control Panel -->
      <div class="card">
        <div class="card-head">
          <div>
            <h3 class="card-title">Broadcast Configuration</h3>
            <p class="card-sub">Pick an emergency preset or write custom instructions</p>
          </div>
        </div>
        <div class="card-body form-grid">
          <div class="field">
            <label class="label">Emergency Preset</label>
            <div class="preset-grid">
              <button
                v-for="p in PRESETS"
                :key="p.key"
                type="button"
                class="preset-btn"
                :class="{ active: form.preset === p.key }"
                @click="applyPreset(p.key)"
              >
                <span style="font-size: 12.5px; font-weight: 700">{{ p.label }}</span>
                <span class="faint" style="font-size: 10px">{{ p.tag }}</span>
              </button>
            </div>
          </div>

          <div class="form-row">
            <div class="field">
              <label class="label">Target Scope</label>
              <select v-model="form.scope_type" class="select" @change="form.scope_value = ''">
                <option value="all">ALL Computers (Entire Organization)</option>
                <option value="location">Specific Location / Building</option>
                <option value="organization">Specific Organization</option>
                <option value="department">Specific Department</option>
                <option value="agents">Specific Computers</option>
              </select>
            </div>
            <div class="field">
              <label class="label">Alert Theme</label>
              <select v-model="form.severity" class="select">
                <option value="emergency">Emergency Red (Fire / Lockdown)</option>
                <option value="critical">Critical Orange (Weather / Cyber)</option>
                <option value="warning">Warning Amber (Notice)</option>
              </select>
            </div>
          </div>

          <div v-if="['organization', 'location', 'department'].includes(form.scope_type)" class="field">
            <label class="label">Select {{ form.scope_type }}</label>
            <input
              v-model="form.scope_value"
              list="emerg-scope-list"
              class="input"
              :placeholder="`Type or select ${form.scope_type} (from Tool 3 Inventory)…`"
            />
            <datalist id="emerg-scope-list">
              <option v-for="v in scopeChoices" :key="v" :value="v" />
            </datalist>
          </div>

          <div v-if="form.scope_type === 'agents'" class="field">
            <label class="label">Select computers ({{ form.agent_ids.length }} chosen)</label>
            <div class="inline wrap" style="gap: 6px">
              <button
                v-for="c in computers"
                :key="c.id"
                type="button"
                class="chip"
                :class="{ active: form.agent_ids.includes(c.id) }"
                @click="toggleAgent(c.id)"
              >{{ c.name }}</button>
              <span v-if="!computers.length" class="faint" style="font-size: 12px">No computers enrolled yet.</span>
            </div>
          </div>

          <div class="field">
            <label class="label">Headline</label>
            <input v-model="form.title" class="input" maxlength="120" />
          </div>

          <div class="field">
            <label class="label">Emergency Instructions</label>
            <textarea v-model="form.message" class="input" rows="3"></textarea>
          </div>

          <div class="grid cols-2" style="gap: 8px">
            <label class="check"><input v-model="form.fullscreen" type="checkbox" /><span style="color: var(--text)">Full-screen takeover (all monitors)</span></label>
            <label class="check"><input v-model="form.play_sound" type="checkbox" /><span style="color: var(--text)">Play audible alarm siren</span></label>
            <label class="check"><input v-model="form.lock_input" type="checkbox" /><span style="color: var(--text)">Lock input until All-Clear</span></label>
            <label class="check"><input v-model="form.require_ack" type="checkbox" /><span style="color: var(--text)">Show "I am safe" button</span></label>
          </div>

          <button
            v-if="admin"
            type="button"
            class="btn btn-emergency"
            style="width: 100%; justify-content: center; padding: 13px 18px; font-size: 14px; letter-spacing: 0.02em"
            @click="requestTrigger"
          >
            <Icon name="alert" :size="18" />
            BROADCAST EMERGENCY TO SCREENS ({{ estimatedTargets }} target{{ estimatedTargets === 1 ? '' : 's' }})
          </button>
          <p v-else class="faint" style="font-size: 12px; margin: 0">Only Administrators can trigger an organization emergency broadcast.</p>
        </div>
      </div>

      <!-- Right: Live Endpoint Screen Takeover Preview -->
      <div class="card">
        <div class="card-head">
          <div>
            <h3 class="card-title">Live Endpoint Screen Preview</h3>
            <p class="card-sub">What appears immediately on every targeted computer monitor</p>
          </div>
          <span class="badge badge-neutral">{{ form.fullscreen ? 'Full-Screen Takeover' : 'Overlay Banner' }}</span>
        </div>
        <div class="card-body">
          <div class="emergency-preview" :class="`sev-${form.severity}`">
            <div style="background: rgba(255, 255, 255, 0.18); padding: 6px 14px; border-radius: 999px; font-size: 11px; font-weight: 800; letter-spacing: 0.12em">
              OPENENDPOINT EMERGENCY TAKEOVER
            </div>
            <div style="font-size: 24px; font-weight: 900; line-height: 1.2; max-width: 440px">
              {{ form.title || 'EMERGENCY ALERT' }}
            </div>
            <p style="font-size: 14px; line-height: 1.6; max-width: 440px; margin: 0; opacity: 0.95">
              {{ form.message || 'Follow emergency procedures immediately.' }}
            </p>
            <div class="inline wrap" style="justify-content: center; gap: 10px; margin-top: 8px; font-size: 11.5px; opacity: 0.85">
              <span v-if="form.play_sound">🔊 Alarm Siren Active</span>
              <span v-if="form.lock_input">🔒 Input Locked Until All-Clear</span>
            </div>
            <div v-if="form.require_ack" style="margin-top: 8px">
              <span style="display: inline-block; background: #ffffff; color: #991b1b; font-weight: 800; font-size: 12.5px; padding: 9px 18px; border-radius: 8px">
                I AM SAFE / ACKNOWLEDGE
              </span>
            </div>
          </div>
          <p class="faint mt-sm" style="font-size: 11.5px">
            Emergency broadcasts are logged in the audit trail and mirrored to Telegram when enabled. Click <strong>SEND ALL CLEAR</strong> once the risk has passed to release all screens.
          </p>
        </div>
      </div>
    </div>

    <!-- History Table -->
    <div class="card flush">
      <div class="card-head" style="padding-bottom: 12px">
        <div>
          <h3 class="card-title">Emergency Broadcast History</h3>
          <p class="card-sub">Audited record of all emergency screen takeovers and drills</p>
        </div>
      </div>
      <div class="table-wrap">
        <table class="data">
          <thead>
            <tr>
              <th>Triggered</th>
              <th>Alert</th>
              <th>Scope</th>
              <th>Status</th>
              <th>Duration</th>
              <th>Triggered By</th>
              <th class="right">Action</th>
            </tr>
          </thead>
          <tbody>
            <tr v-if="loading">
              <td colspan="7"><div class="empty"><span class="spinner"></span> Loading…</div></td>
            </tr>
            <tr v-else-if="!broadcasts.length">
              <td colspan="7"><div class="empty">No emergency broadcasts have been triggered.</div></td>
            </tr>
            <tr v-for="b in broadcasts" :key="b.id">
              <td class="mono faint nowrap">{{ fmtDateTime(b.created_at) }}</td>
              <td>
                <div class="cell-main">{{ b.title }}</div>
                <div class="cell-sub" style="max-width: 340px"><div class="truncate">{{ b.message }}</div></div>
              </td>
              <td><span class="badge badge-neutral">{{ scopeLabel(b) }} ({{ b.target_count }})</span></td>
              <td>
                <span class="badge" :class="b.status === 'active' ? 'badge-emergency' : 'badge-good'">
                  {{ b.status === 'active' ? 'ACTIVE' : 'All Clear' }}
                </span>
              </td>
              <td class="mono faint nowrap">
                {{ b.cleared_at ? fmtDuration(Math.max(1, Math.round((b.cleared_at - b.created_at) / 1000))) : 'Ongoing' }}
              </td>
              <td class="muted">
                {{ b.triggered_by }}
                <div v-if="b.cleared_by" class="cell-sub">Cleared by {{ b.cleared_by }}</div>
              </td>
              <td class="right">
                <button
                  v-if="admin && b.status === 'active'"
                  class="btn btn-sm btn-primary"
                  :disabled="clearingId === b.id"
                  @click="sendAllClear(b)"
                >
                  All Clear
                </button>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>

    <!-- Fast 1-Step Confirmation Modal -->
    <Modal
      :open="showConfirm"
      title="Confirm Emergency Screen Broadcast"
      subtitle="This will immediately display an emergency alert across all targeted endpoints."
      width="480px"
      @close="showConfirm = false"
    >
      <div class="form-grid">
        <div class="card" style="padding: 12px 14px; border-color: var(--crit); background: rgba(220, 38, 38, 0.06)">
          <div style="font-weight: 800; color: var(--crit)">{{ form.title }}</div>
          <div style="font-size: 12.5px; color: var(--text); margin-top: 4px">{{ form.message }}</div>
        </div>
        <div class="faint" style="font-size: 12.5px">
          Scope: <strong style="color: var(--text)">{{ form.scope_type === 'all' ? 'All computers' : `${form.scope_type} (${form.scope_value || form.agent_ids.length})` }}</strong>
          · Target endpoints: <strong style="color: var(--text)">{{ estimatedTargets }}</strong>
        </div>
      </div>
      <template #footer>
        <button class="btn" @click="showConfirm = false">Cancel</button>
        <button class="btn btn-emergency" :disabled="sending" @click="confirmTrigger">
          {{ sending ? 'Broadcasting…' : 'CONFIRM & BROADCAST NOW' }}
        </button>
      </template>
    </Modal>
  </div>
</template>
