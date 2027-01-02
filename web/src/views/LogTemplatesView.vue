<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue'
import { useRouter } from 'vue-router'
import Icon from '../components/Icon.vue'
import Modal from '../components/Modal.vue'
import ToolTabs from '../components/ToolTabs.vue'
import { api } from '../api'
import { toast } from '../toast'
import { confirmDialog } from '../confirm'
import { canOperate } from '../session'
import { findToolById } from '../tools'
import type { Agent, LogTemplate } from '../types'

const router = useRouter()
const toolTabs = findToolById('tool2')?.tabs || []
const operator = computed(() => canOperate())

const templates = ref<LogTemplate[]>([])
const agents = ref<Agent[]>([])
const loading = ref(true)
const search = ref('')
const threatFilter = ref<'all' | 'emergency' | 'high' | 'low'>('all')

const showModal = ref(false)
const editing = ref<LogTemplate | null>(null)
const saving = ref(false)
const form = reactive({
  event_id: '',
  platform: 'windows',
  title: '',
  match_source: '',
  match_pattern: '',
  threat_level: 'high' as 'low' | 'high' | 'emergency',
  explanation: '',
  recommended_action: '',
  alert_enabled: true,
})

// Quick ignore modal directly from a template
const showIgnore = ref(false)
const ignoreTpl = ref<LogTemplate | null>(null)
const ignoreAgentId = ref('')
const ignoreReason = ref('')
const savingIgnore = ref(false)

const emergencyCount = computed(() => templates.value.filter((t) => t.threat_level === 'emergency').length)
const highCount = computed(() => templates.value.filter((t) => t.threat_level === 'high').length)
const lowCount = computed(() => templates.value.filter((t) => t.threat_level === 'low').length)

const filtered = computed(() => {
  const q = search.value.trim().toLowerCase()
  return templates.value.filter((t) => {
    if (threatFilter.value !== 'all' && t.threat_level !== threatFilter.value) return false
    if (!q) return true
    return (
      t.title.toLowerCase().includes(q) ||
      t.event_id.toLowerCase().includes(q) ||
      t.explanation.toLowerCase().includes(q) ||
      t.match_pattern.toLowerCase().includes(q) ||
      t.platform.toLowerCase().includes(q)
    )
  })
})

async function load() {
  loading.value = true
  try {
    const [tplRes, agRes] = await Promise.all([
      api<{ templates: LogTemplate[] }>('/logs/templates'),
      api<{ agents: Agent[] }>('/agents'),
    ])
    templates.value = tplRes.templates
    agents.value = agRes.agents
  } catch (e: any) {
    toast(e?.message || 'Failed to load log templates', 'error')
  } finally {
    loading.value = false
  }
}

function openNew() {
  editing.value = null
  form.event_id = ''
  form.platform = 'windows'
  form.title = ''
  form.match_source = ''
  form.match_pattern = ''
  form.threat_level = 'high'
  form.explanation = ''
  form.recommended_action = ''
  form.alert_enabled = true
  showModal.value = true
}

function openEdit(t: LogTemplate) {
  editing.value = t
  form.event_id = t.event_id
  form.platform = t.platform
  form.title = t.title
  form.match_source = t.match_source
  form.match_pattern = t.match_pattern
  form.threat_level = t.threat_level
  form.explanation = t.explanation
  form.recommended_action = t.recommended_action
  form.alert_enabled = t.alert_enabled
  showModal.value = true
}

async function saveTemplate() {
  if (!form.title.trim() || !form.explanation.trim()) {
    toast('Title and explanation are required', 'error')
    return
  }
  saving.value = true
  const payload = {
    event_id: form.event_id.trim(),
    platform: form.platform,
    title: form.title.trim(),
    match_source: form.match_source.trim(),
    match_pattern: form.match_pattern.trim(),
    threat_level: form.threat_level,
    explanation: form.explanation.trim(),
    recommended_action: form.recommended_action.trim(),
    alert_enabled: form.alert_enabled,
  }
  try {
    if (editing.value) {
      await api(`/logs/templates/${editing.value.id}`, { method: 'PATCH', body: payload })
      toast('Log template updated')
    } else {
      await api('/logs/templates', { method: 'POST', body: payload })
      toast('Log template created')
    }
    showModal.value = false
    await load()
  } catch (e: any) {
    toast(e?.message || 'Save failed', 'error')
  } finally {
    saving.value = false
  }
}

async function toggleAlert(t: LogTemplate) {
  if (!operator.value) return
  try {
    await api(`/logs/templates/${t.id}`, {
      method: 'PATCH',
      body: { alert_enabled: !t.alert_enabled },
    })
    t.alert_enabled = !t.alert_enabled
    toast(t.alert_enabled ? `Alerts enabled for "${t.title}"` : `"${t.title}" set to Log Only (no Telegram spam)`)
  } catch (e: any) {
    toast(e?.message || 'Update failed', 'error')
  }
}

async function removeTemplate(t: LogTemplate) {
  const ok = await confirmDialog({
    title: 'Delete Log Template',
    message: `Delete template "${t.title}"?`,
    confirmText: 'Delete',
    tone: 'danger',
  })
  if (!ok) return
  try {
    await api(`/logs/templates/${t.id}`, { method: 'DELETE' })
    toast('Template deleted')
    await load()
  } catch (e: any) {
    toast(e?.message || 'Delete failed', 'error')
  }
}

function openQuickIgnore(t: LogTemplate) {
  ignoreTpl.value = t
  ignoreAgentId.value = ''
  ignoreReason.value = ''
  showIgnore.value = true
}

async function createQuickIgnore() {
  if (!ignoreTpl.value) return
  savingIgnore.value = true
  try {
    const scopeName = ignoreAgentId.value
      ? agents.value.find((a) => a.id === ignoreAgentId.value)?.name || 'machine'
      : 'all machines'
    await api('/logs/ignores', {
      method: 'POST',
      body: {
        name: `Ignore "${ignoreTpl.value.title}" on ${scopeName}`,
        agent_id: ignoreAgentId.value || null,
        template_id: ignoreTpl.value.id,
        event_id: ignoreTpl.value.event_id,
        reason: ignoreReason.value.trim(),
      },
    })
    showIgnore.value = false
    toast(`Ignore rule added for ${scopeName}`)
    router.push('/tools/logs/ignores')
  } catch (e: any) {
    toast(e?.message || 'Failed to add ignore rule', 'error')
  } finally {
    savingIgnore.value = false
  }
}

function threatLabel(lvl: string) {
  if (lvl === 'emergency') return 'Emergency'
  if (lvl === 'high') return 'High'
  return 'Low'
}

onMounted(load)
</script>

<template>
  <div>
    <div class="page-head">
      <div>
        <h1 class="page-title">Log Templates</h1>
        <p class="page-sub">Pre-configured Windows security &amp; critical event explanations, threat levels, and alert controls.</p>
      </div>
      <div class="page-actions">
        <button class="btn" @click="load"><Icon name="refresh" :size="15" /> Refresh</button>
        <button v-if="operator" class="btn btn-primary" @click="openNew">
          <Icon name="plus" :size="15" /> New Template
        </button>
      </div>
    </div>

    <ToolTabs :tabs="toolTabs" />

    <div class="card flush">
      <div class="card-head" style="padding-bottom: 14px">
        <div class="toolbar" style="width: 100%">
          <div class="search-box">
            <Icon name="search" />
            <input v-model="search" class="input" placeholder="Search Event ID (e.g. 1102, 4625, 7045) or keyword…" />
          </div>
          <div class="range-pills">
            <button class="range-pill" :class="{ active: threatFilter === 'all' }" @click="threatFilter = 'all'">All ({{ templates.length }})</button>
            <button class="range-pill" :class="{ active: threatFilter === 'emergency' }" @click="threatFilter = 'emergency'">Emergency ({{ emergencyCount }})</button>
            <button class="range-pill" :class="{ active: threatFilter === 'high' }" @click="threatFilter = 'high'">High ({{ highCount }})</button>
            <button class="range-pill" :class="{ active: threatFilter === 'low' }" @click="threatFilter = 'low'">Low ({{ lowCount }})</button>
          </div>
        </div>
      </div>

      <div class="table-wrap">
        <table class="data">
          <thead>
            <tr>
              <th>Match / Event ID</th>
              <th>Pre-Message Explanation</th>
              <th>Threat Level</th>
              <th>Alerts / Telegram</th>
              <th class="right">Actions</th>
            </tr>
          </thead>
          <tbody>
            <tr v-if="loading">
              <td colspan="5"><div class="empty"><span class="spinner"></span> Loading templates…</div></td>
            </tr>
            <tr v-else-if="!filtered.length">
              <td colspan="5"><div class="empty">No log templates match your search.</div></td>
            </tr>
            <tr v-for="t in filtered" :key="t.id">
              <td class="nowrap">
                <div class="inline" style="gap: 6px">
                  <span v-if="t.event_id" class="badge badge-neutral mono">ID {{ t.event_id }}</span>
                  <span v-else class="badge badge-neutral">Pattern</span>
                  <span class="faint" style="font-size: 11px; text-transform: capitalize">{{ t.platform }}</span>
                </div>
                <div v-if="t.match_pattern" class="cell-sub mono" style="max-width: 180px">
                  <div class="truncate" :title="t.match_pattern">{{ t.match_pattern }}</div>
                </div>
              </td>

              <td style="min-width: 320px; max-width: 580px">
                <div class="cell-main">{{ t.title }}</div>
                <div style="font-size: 12px; color: var(--muted); margin-top: 3px; line-height: 1.45">
                  {{ t.explanation }}
                </div>
                <div v-if="t.recommended_action" style="font-size: 11.5px; color: var(--primary-ink); margin-top: 4px; font-weight: 600">
                  Action: {{ t.recommended_action }}
                </div>
              </td>

              <td class="nowrap">
                <span class="badge" :class="`badge-${t.threat_level}`">{{ threatLabel(t.threat_level) }}</span>
              </td>

              <td class="nowrap">
                <button
                  class="btn btn-sm"
                  :class="t.alert_enabled ? 'btn-primary' : ''"
                  :disabled="!operator"
                  :title="t.alert_enabled ? 'Click to switch to Log Only (stop Telegram alerts)' : 'Click to enable alerts'"
                  @click="toggleAlert(t)"
                >
                  {{ t.alert_enabled ? 'Alerts ON' : 'Log Only' }}
                </button>
              </td>

              <td class="right nowrap">
                <div class="cell-actions">
                  <button v-if="operator" class="btn btn-sm" title="Mute on specific machine or all" @click="openQuickIgnore(t)">Mute…</button>
                  <button v-if="operator" class="btn btn-icon btn-sm" title="Edit template" @click="openEdit(t)"><Icon name="edit" :size="13" /></button>
                  <button v-if="operator" class="btn btn-icon btn-sm btn-danger" title="Delete template" @click="removeTemplate(t)"><Icon name="trash" :size="13" /></button>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>

    <!-- Create / Edit Template Modal -->
    <Modal
      :open="showModal"
      :title="editing ? 'Edit log template' : 'New log template'"
      subtitle="Attach a plain-English explanation and threat level whenever matching logs arrive."
      width="580px"
      @close="showModal = false"
    >
      <div class="form-grid">
        <div class="form-row">
          <div class="field">
            <label class="label">Windows Event ID(s)</label>
            <input v-model="form.event_id" class="input mono" placeholder="e.g. 4625 or 1116,1117" />
          </div>
          <div class="field">
            <label class="label">Platform</label>
            <select v-model="form.platform" class="select">
              <option value="windows">Windows</option>
              <option value="linux">Linux</option>
              <option value="any">Any OS</option>
            </select>
          </div>
        </div>
        <div class="form-row">
          <div class="field">
            <label class="label">Template title</label>
            <input v-model="form.title" class="input" placeholder="e.g. Failed Windows Logon Attempt" />
          </div>
          <div class="field">
            <label class="label">Threat level</label>
            <select v-model="form.threat_level" class="select">
              <option value="low">Low</option>
              <option value="high">High</option>
              <option value="emergency">Emergency</option>
            </select>
          </div>
        </div>
        <div class="form-row">
          <div class="field">
            <label class="label">Match source (optional)</label>
            <input v-model="form.match_source" class="input mono" placeholder="e.g. Security, sshd" />
          </div>
          <div class="field">
            <label class="label">Match keywords (optional, comma-separated)</label>
            <input v-model="form.match_pattern" class="input mono" placeholder="e.g. failed password, invalid user" />
          </div>
        </div>
        <div class="field">
          <label class="label">Explanation pre-message (what this log means)</label>
          <textarea v-model="form.explanation" class="input" rows="3" placeholder="Plain-English explanation shown alongside the log and inside Telegram alerts…"></textarea>
        </div>
        <div class="field">
          <label class="label">Recommended action (optional)</label>
          <input v-model="form.recommended_action" class="input" placeholder="What the IT operator should check or do next" />
        </div>
        <label class="check">
          <input v-model="form.alert_enabled" type="checkbox" />
          <span style="color: var(--text)">Send alerts / Telegram notifications for this template (uncheck for Log Only)</span>
        </label>
      </div>
      <template #footer>
        <button class="btn" @click="showModal = false">Cancel</button>
        <button class="btn btn-primary" :disabled="saving" @click="saveTemplate">
          {{ saving ? 'Saving…' : 'Save Template' }}
        </button>
      </template>
    </Modal>

    <!-- Quick Mute Modal -->
    <Modal
      :open="showIgnore"
      title="Mute alerts for this template"
      :subtitle="ignoreTpl ? `Choose whether to ignore '${ignoreTpl.title}' on one computer or all computers.` : ''"
      width="460px"
      @close="showIgnore = false"
    >
      <div class="form-grid">
        <div class="field">
          <label class="label">Target computer</label>
          <select v-model="ignoreAgentId" class="select">
            <option value="">All computers (organization-wide)</option>
            <option v-for="a in agents" :key="a.id" :value="a.id">{{ a.name }} ({{ a.hostname }})</option>
          </select>
        </div>
        <div class="field">
          <label class="label">Reason (optional)</label>
          <input v-model="ignoreReason" class="input" placeholder="e.g. Known noisy lab machine or scheduled task" />
        </div>
      </div>
      <template #footer>
        <button class="btn" @click="showIgnore = false">Cancel</button>
        <button class="btn btn-primary" :disabled="savingIgnore" @click="createQuickIgnore">
          {{ savingIgnore ? 'Saving…' : 'Create Ignore Rule' }}
        </button>
      </template>
    </Modal>
  </div>
</template>
