<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue'
import Icon from '../components/Icon.vue'
import Modal from '../components/Modal.vue'
import ToolTabs from '../components/ToolTabs.vue'
import { api } from '../api'
import { toast } from '../toast'
import { confirmDialog } from '../confirm'
import { canOperate } from '../session'
import { findToolById } from '../tools'
import { relative } from '../utils'
import type { Agent, LogIgnoreRule, LogTemplate } from '../types'

const toolTabs = findToolById('tool2')?.tabs || []
const operator = computed(() => canOperate())

const ignores = ref<LogIgnoreRule[]>([])
const agents = ref<Agent[]>([])
const templates = ref<LogTemplate[]>([])
const loading = ref(true)

const showModal = ref(false)
const saving = ref(false)
const form = reactive({
  name: '',
  agent_id: '',
  template_id: '',
  event_id: '',
  match_source: '',
  match_text: '',
  reason: '',
})

async function load() {
  loading.value = true
  try {
    const [ig, ag, tpl] = await Promise.all([
      api<{ ignores: LogIgnoreRule[] }>('/logs/ignores'),
      api<{ agents: Agent[] }>('/agents'),
      api<{ templates: LogTemplate[] }>('/logs/templates'),
    ])
    ignores.value = ig.ignores
    agents.value = ag.agents
    templates.value = tpl.templates
  } catch (e: any) {
    toast(e?.message || 'Failed to load ignore rules', 'error')
  } finally {
    loading.value = false
  }
}

function openNew() {
  form.name = ''
  form.agent_id = ''
  form.template_id = ''
  form.event_id = ''
  form.match_source = ''
  form.match_text = ''
  form.reason = ''
  showModal.value = true
}

function onTemplatePick() {
  const t = templates.value.find((x) => x.id === form.template_id)
  if (t) {
    if (!form.name.trim()) form.name = `Ignore ${t.title}`
    if (t.event_id && !form.event_id.trim()) form.event_id = t.event_id
  }
}

async function createRule() {
  if (!form.name.trim()) {
    toast('Rule name is required', 'error')
    return
  }
  saving.value = true
  try {
    await api('/logs/ignores', {
      method: 'POST',
      body: {
        name: form.name.trim(),
        agent_id: form.agent_id || null,
        template_id: form.template_id || null,
        event_id: form.event_id.trim(),
        match_source: form.match_source.trim(),
        match_text: form.match_text.trim(),
        reason: form.reason.trim(),
      },
    })
    showModal.value = false
    toast('Ignore rule created')
    await load()
  } catch (e: any) {
    toast(e?.message || 'Failed to create ignore rule', 'error')
  } finally {
    saving.value = false
  }
}

async function toggleRule(r: LogIgnoreRule) {
  if (!operator.value) return
  try {
    await api(`/logs/ignores/${r.id}`, { method: 'PATCH', body: { enabled: !r.enabled } })
    r.enabled = !r.enabled
    toast(r.enabled ? 'Ignore rule enabled' : 'Ignore rule paused')
  } catch (e: any) {
    toast(e?.message || 'Update failed', 'error')
  }
}

async function deleteRule(r: LogIgnoreRule) {
  const ok = await confirmDialog({
    title: 'Delete Ignore Rule',
    message: `Delete ignore rule "${r.name}"?`,
    confirmText: 'Delete Rule',
    tone: 'danger',
  })
  if (!ok) return
  try {
    await api(`/logs/ignores/${r.id}`, { method: 'DELETE' })
    toast('Ignore rule deleted')
    await load()
  } catch (e: any) {
    toast(e?.message || 'Delete failed', 'error')
  }
}

onMounted(load)
</script>

<template>
  <div>
    <div class="page-head">
      <div>
        <h1 class="page-title">Log Ignore Rules</h1>
        <p class="page-sub">Suppress noisy logs from triggering alerts or Telegram spam on a specific computer or across all computers.</p>
      </div>
      <div class="page-actions">
        <button class="btn" @click="load"><Icon name="refresh" :size="15" /> Refresh</button>
        <button v-if="operator" class="btn btn-primary" @click="openNew">
          <Icon name="plus" :size="15" /> Add Ignore Rule
        </button>
      </div>
    </div>

    <ToolTabs :tabs="toolTabs" />

    <div class="card flush">
      <div class="table-wrap">
        <table class="data">
          <thead>
            <tr>
              <th>Rule</th>
              <th>Scope</th>
              <th>Matches</th>
              <th>Status</th>
              <th>Created</th>
              <th class="right">Actions</th>
            </tr>
          </thead>
          <tbody>
            <tr v-if="loading">
              <td colspan="6"><div class="empty"><span class="spinner"></span> Loading ignore rules…</div></td>
            </tr>
            <tr v-else-if="!ignores.length">
              <td colspan="6">
                <div class="empty">
                  <Icon name="shield" />
                  <div style="font-weight: 600; color: var(--text)">No custom ignore rules yet</div>
                  <p style="max-width: 440px; margin: 6px auto 14px">
                    Add an ignore rule here — or click <strong>Ignore</strong> on any log or template — to stop specific events from alerting on one machine or all machines.
                  </p>
                  <button v-if="operator" class="btn btn-primary btn-sm" @click="openNew">
                    <Icon name="plus" :size="14" /> Add Ignore Rule
                  </button>
                </div>
              </td>
            </tr>
            <tr v-for="r in ignores" :key="r.id">
              <td>
                <div class="cell-main">{{ r.name }}</div>
                <div v-if="r.reason" class="cell-sub">{{ r.reason }}</div>
              </td>

              <td class="nowrap">
                <span v-if="r.agent_id" class="badge badge-info">{{ r.agent_name || r.agent_id }}</span>
                <span v-else class="badge badge-neutral">All machines</span>
              </td>

              <td>
                <div class="inline wrap" style="gap: 5px">
                  <span v-if="r.template_title" class="badge badge-neutral">{{ r.template_title }}</span>
                  <span v-if="r.event_id" class="badge badge-neutral mono">ID {{ r.event_id }}</span>
                  <span v-if="r.match_source" class="badge badge-neutral mono">src: {{ r.match_source }}</span>
                  <span v-if="r.match_text" class="badge badge-neutral mono">"{{ r.match_text }}"</span>
                </div>
              </td>

              <td class="nowrap">
                <button
                  class="btn btn-sm"
                  :class="r.enabled ? 'btn-primary' : ''"
                  :disabled="!operator"
                  @click="toggleRule(r)"
                >
                  {{ r.enabled ? 'Active' : 'Paused' }}
                </button>
              </td>

              <td class="faint nowrap">{{ relative(r.created_at) }}</td>

              <td class="right nowrap">
                <button v-if="operator" class="btn btn-icon btn-sm btn-danger" title="Delete ignore rule" @click="deleteRule(r)">
                  <Icon name="trash" :size="13" />
                </button>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>

    <Modal
      :open="showModal"
      title="Add log ignore rule"
      subtitle="Matching logs will still be stored for auditing, but will not create alerts or Telegram messages."
      width="540px"
      @close="showModal = false"
    >
      <div class="form-grid">
        <div class="field">
          <label class="label">Rule name</label>
          <input v-model="form.name" class="input" placeholder="e.g. Ignore Event 4625 on Printer Server" />
        </div>
        <div class="form-row">
          <div class="field">
            <label class="label">Apply to</label>
            <select v-model="form.agent_id" class="select">
              <option value="">All machines (global)</option>
              <option v-for="a in agents" :key="a.id" :value="a.id">{{ a.name }} ({{ a.hostname }})</option>
            </select>
          </div>
          <div class="field">
            <label class="label">Log template (optional)</label>
            <select v-model="form.template_id" class="select" @change="onTemplatePick">
              <option value="">Any / custom match</option>
              <option v-for="t in templates" :key="t.id" :value="t.id">
                {{ t.event_id ? `[${t.event_id}] ` : '' }}{{ t.title }}
              </option>
            </select>
          </div>
        </div>
        <div class="form-row">
          <div class="field">
            <label class="label">Event ID (optional)</label>
            <input v-model="form.event_id" class="input mono" placeholder="e.g. 4625 or 10016" />
          </div>
          <div class="field">
            <label class="label">Source contains (optional)</label>
            <input v-model="form.match_source" class="input mono" placeholder="e.g. DistributedCOM" />
          </div>
        </div>
        <div class="field">
          <label class="label">Message contains (optional)</label>
          <input v-model="form.match_text" class="input mono" placeholder="e.g. svc_backup or specific harmless message" />
        </div>
        <div class="field">
          <label class="label">Reason (optional)</label>
          <input v-model="form.reason" class="input" placeholder="Why this log is ignored" />
        </div>
      </div>
      <template #footer>
        <button class="btn" @click="showModal = false">Cancel</button>
        <button class="btn btn-primary" :disabled="saving" @click="createRule">
          {{ saving ? 'Saving…' : 'Save Ignore Rule' }}
        </button>
      </template>
    </Modal>
  </div>
</template>
