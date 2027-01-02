<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue'
import Icon from '../components/Icon.vue'
import Modal from '../components/Modal.vue'
import SeverityBadge from '../components/SeverityBadge.vue'
import ToolTabs from '../components/ToolTabs.vue'
import { api, downloadBlob } from '../api'
import { toast } from '../toast'
import { confirmDialog } from '../confirm'
import { canOperate } from '../session'
import { findToolById } from '../tools'
import { fmtBytes, fmtDateTime, fmtDuration, fmtEnergy, fmtNumber, fmtPct, fmtTemp, fmtW, money, relative } from '../utils'
import type { Agent } from '../types'

interface ReportTemplate {
  id: string
  name: string
  description: string
  config: {
    sources?: string[]
    hours?: number
    agent_ids?: string[]
  }
  created_by: string
  created_at: number
  updated_at: number
}

interface ReportResult {
  generated_at: number
  range: { from: number; to: number; hours: number }
  sources: string[]
  sections: {
    tool1?: {
      samples: number
      cpu_mean: number | null
      mem_mean: number | null
      cpu_temp_max: number | null
      gpu_temp_max: number | null
      power_mean_w: number | null
      total_kwh: number
      cost: number
      currency: string
      electricity_rate: number
      computers_count?: number
      per_computer?: Array<{
        agent_id: string
        name: string
        hostname: string
        runtime_seconds: number
        power_mean_w: number
        total_kwh: number
        cost: number
      }>
    }
    tool2?: {
      total_logs: number
      by_severity: Record<string, number>
      highlights: Array<{ id: number; ts: number; severity: string; category: string; source: string; message: string; agent_name: string | null }>
    }
    tool3?: {
      total: number
      online: number
      linux: number
      windows: number
      total_ram_bytes: number
      total_disk_bytes: number
      computers: Array<{ id: string; name: string; hostname: string; os: string; arch: string; version: string; online: boolean; mem_total: number | null; disk_total: number | null; notes: string }>
    }
    tool4?: {
      packages: number
      deployments_total: number
      deployments_by_status: Record<string, number>
      remote_actions: number
    }
    tool5?: {
      total_alerts: number
      by_status: Record<string, number>
      rules_enabled: number
      rules_total: number
    }
  }
}

const SOURCE_OPTIONS = [
  { key: 'tool1', label: 'Tool 1 · Hardware & Energy' },
  { key: 'tool2', label: 'Tool 2 · Logs' },
  { key: 'tool3', label: 'Tool 3 · Computer Inventory' },
  { key: 'tool4', label: 'Tool 4 · Remote & Software' },
  { key: 'tool5', label: 'Tool 5 · Alerting' },
]

const PRESETS = [
  { name: 'Monthly Organization Power', sources: ['tool1'], hours: 720 },
  { name: 'Full Endpoint Report', sources: ['tool1', 'tool2', 'tool3', 'tool4', 'tool5'], hours: 168 },
  { name: 'Security & Logs Audit', sources: ['tool2', 'tool5'], hours: 168 },
  { name: 'Hardware & Asset Summary', sources: ['tool1', 'tool3', 'tool4'], hours: 720 },
]

const toolTabs = findToolById('tool6')?.tabs || []
const operator = computed(() => canOperate())
const templates = ref<ReportTemplate[]>([])
const agents = ref<Agent[]>([])
const loading = ref(true)
const running = ref(false)
const activeTitle = ref('Full Endpoint Report')
const result = ref<ReportResult | null>(null)

const showModal = ref(false)
const editing = ref<ReportTemplate | null>(null)
const saving = ref(false)
const form = reactive({
  name: '',
  description: '',
  sources: ['tool1', 'tool2', 'tool3', 'tool4', 'tool5'] as string[],
  hours: 168,
  agent_ids: [] as string[],
})

async function load() {
  loading.value = true
  try {
    const [r, a] = await Promise.all([
      api<{ reports: ReportTemplate[] }>('/reporting/reports'),
      api<{ agents: Agent[] }>('/agents'),
    ])
    templates.value = r.reports
    agents.value = a.agents
  } catch (e: any) {
    toast(e?.message || 'Failed to load reports', 'error')
  } finally {
    loading.value = false
  }
}

async function runReport(title: string, sources: string[], hours: number, agentIds: string[] = []) {
  running.value = true
  activeTitle.value = title
  try {
    result.value = await api<ReportResult>('/reporting/run', {
      method: 'POST',
      body: { sources, hours, agent_ids: agentIds },
    })
  } catch (e: any) {
    toast(e?.message || 'Failed to generate report', 'error')
  } finally {
    running.value = false
  }
}

function openNew() {
  editing.value = null
  form.name = ''
  form.description = ''
  form.sources = ['tool1', 'tool2', 'tool3', 'tool4', 'tool5']
  form.hours = 168
  form.agent_ids = []
  showModal.value = true
}

function openEdit(tpl: ReportTemplate) {
  editing.value = tpl
  form.name = tpl.name
  form.description = tpl.description || ''
  form.sources = tpl.config?.sources?.length ? [...tpl.config.sources] : ['tool1', 'tool2']
  form.hours = tpl.config?.hours || 168
  form.agent_ids = tpl.config?.agent_ids ? [...tpl.config.agent_ids] : []
  showModal.value = true
}

function toggleSource(key: string) {
  if (form.sources.includes(key)) {
    if (form.sources.length === 1) return
    form.sources = form.sources.filter((s) => s !== key)
  } else {
    form.sources = [...form.sources, key]
  }
}

function toggleAgent(id: string) {
  form.agent_ids = form.agent_ids.includes(id)
    ? form.agent_ids.filter((a) => a !== id)
    : [...form.agent_ids, id]
}

async function saveTemplate() {
  if (!form.name.trim()) {
    toast('Report name is required', 'error')
    return
  }
  saving.value = true
  const payload = {
    name: form.name.trim(),
    description: form.description.trim(),
    config: { sources: form.sources, hours: form.hours, agent_ids: form.agent_ids },
  }
  try {
    if (editing.value) {
      await api(`/reporting/reports/${editing.value.id}`, { method: 'PATCH', body: payload })
      toast('Report template updated')
    } else {
      await api('/reporting/reports', { method: 'POST', body: payload })
      toast('Report template saved')
    }
    showModal.value = false
    await load()
    runReport(payload.name, form.sources, form.hours, form.agent_ids)
  } catch (e: any) {
    toast(e?.message || 'Save failed', 'error')
  } finally {
    saving.value = false
  }
}

async function deleteTemplate(tpl: ReportTemplate) {
  const ok = await confirmDialog({
    title: 'Delete Report Template',
    message: `Delete report "${tpl.name}"?`,
    confirmText: 'Delete Report',
    tone: 'danger',
  })
  if (!ok) return
  try {
    await api(`/reporting/reports/${tpl.id}`, { method: 'DELETE' })
    toast('Report deleted')
    load()
  } catch (e: any) {
    toast(e?.message || 'Delete failed', 'error')
  }
}

function exportJson() {
  if (!result.value) return
  const blob = new Blob([JSON.stringify({ title: activeTitle.value, ...result.value }, null, 2)], {
    type: 'application/json',
  })
  downloadBlob(blob, `openendpoint-report-${new Date().toISOString().slice(0, 10)}.json`)
  toast('Report exported (JSON)')
}

function printReport() {
  window.print()
}

function sourceNames(keys: string[] | undefined) {
  if (!keys?.length) return 'All tools'
  return keys.map((k) => k.replace('tool', 'Tool ')).join(', ')
}

onMounted(async () => {
  await load()
  runReport('Full Endpoint Report', ['tool1', 'tool2', 'tool3', 'tool4', 'tool5'], 168)
})
</script>

<template>
  <div>
    <div class="page-head no-print">
      <div>
        <h1 class="page-title">Reporting</h1>
        <p class="page-sub">Build, save and run custom reports combining data from any tool.</p>
      </div>
      <div class="page-actions">
        <button v-if="operator" class="btn btn-primary" @click="openNew">
          <Icon name="plus" :size="15" /> New report
        </button>
      </div>
    </div>

    <ToolTabs :tabs="toolTabs" class="no-print" />

    <!-- Saved Templates & Quick Presets -->
    <div class="grid cols-3 mb no-print">
      <div class="card span-2 flush">
        <div class="card-head" style="padding-bottom: 12px">
          <div>
            <h3 class="card-title">Saved Reports</h3>
            <p class="card-sub">Reusable report definitions stored in PostgreSQL</p>
          </div>
        </div>
        <div class="table-wrap">
          <table class="data">
            <thead>
              <tr>
                <th>Report</th>
                <th>Sources</th>
                <th>Window</th>
                <th>Updated</th>
                <th class="right">Actions</th>
              </tr>
            </thead>
            <tbody>
              <tr v-if="loading"><td colspan="5"><div class="empty"><span class="spinner"></span> Loading…</div></td></tr>
              <tr v-else-if="!templates.length">
                <td colspan="5"><div class="empty" style="padding: 22px">No custom reports saved yet. Click <strong>New report</strong> or run a quick preset on the right.</div></td>
              </tr>
              <tr v-for="t in templates" :key="t.id">
                <td>
                  <div class="cell-main">{{ t.name }}</div>
                  <div v-if="t.description" class="cell-sub">{{ t.description }}</div>
                </td>
                <td class="muted">{{ sourceNames(t.config?.sources) }}</td>
                <td class="mono faint">{{ t.config?.hours || 168 }}h</td>
                <td class="faint nowrap">{{ relative(t.updated_at) }}</td>
                <td>
                  <div class="cell-actions">
                    <button
                      class="btn btn-sm btn-primary"
                      @click="runReport(t.name, t.config?.sources || ['tool1'], t.config?.hours || 168, t.config?.agent_ids || [])"
                    >
                      <Icon name="play" :size="12" /> Run
                    </button>
                    <button v-if="operator" class="btn btn-icon btn-sm" title="Edit" @click="openEdit(t)"><Icon name="edit" :size="13" /></button>
                    <button v-if="operator" class="btn btn-icon btn-sm btn-danger" title="Delete" @click="deleteTemplate(t)"><Icon name="trash" :size="13" /></button>
                  </div>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </div>

      <div class="card">
        <div class="card-head">
          <div>
            <h3 class="card-title">Quick Presets</h3>
            <p class="card-sub">Run immediately without saving</p>
          </div>
        </div>
        <div class="card-body" style="display: flex; flex-direction: column; gap: 8px">
          <button
            v-for="p in PRESETS"
            :key="p.name"
            class="btn"
            style="justify-content: space-between"
            @click="runReport(p.name, p.sources, p.hours)"
          >
            <span>{{ p.name }}</span>
            <span class="faint" style="font-size: 11px">{{ p.hours / 24 }}d</span>
          </button>
        </div>
      </div>
    </div>

    <!-- Live Report Output -->
    <div class="card">
      <div class="card-head" style="padding-bottom: 14px; border-bottom: 1px solid var(--line)">
        <div>
          <h3 class="card-title" style="font-size: 16px">{{ activeTitle }}</h3>
          <p class="card-sub" v-if="result">
            Generated {{ fmtDateTime(result.generated_at) }} · Last {{ result.range.hours }}h · {{ sourceNames(result.sources) }}
          </p>
        </div>
        <div class="card-actions no-print">
          <button class="btn btn-sm" :disabled="!result" @click="exportJson"><Icon name="download" :size="14" /> JSON</button>
          <button class="btn btn-sm btn-primary" :disabled="!result" @click="printReport"><Icon name="file" :size="14" /> Print / PDF</button>
        </div>
      </div>

      <div class="card-body">
        <div v-if="running" class="loading-page"><span class="spinner" style="width: 24px; height: 24px"></span> Generating report…</div>
        <div v-else-if="!result" class="empty">Select or create a report above to preview it.</div>

        <div v-else style="display: flex; flex-direction: column; gap: 22px">
          <!-- Tool 1 Section -->
          <section v-if="result.sections.tool1">
            <div class="label mb">Tool 1 · Organization Hardware &amp; Energy</div>
            <div class="grid cols-5 mb">
              <div class="mini-stat"><div class="k">Total Energy</div><div class="v">{{ fmtEnergy(result.sections.tool1.total_kwh) }}</div></div>
              <div class="mini-stat"><div class="k">Total Cost</div><div class="v">{{ money(result.sections.tool1.cost, result.sections.tool1.currency) }}</div></div>
              <div class="mini-stat"><div class="k">Avg Power</div><div class="v">{{ fmtW(result.sections.tool1.power_mean_w) }}</div></div>
              <div class="mini-stat"><div class="k">Avg CPU / Mem</div><div class="v">{{ fmtPct(result.sections.tool1.cpu_mean) }} / {{ fmtPct(result.sections.tool1.mem_mean) }}</div></div>
              <div class="mini-stat"><div class="k">Peak CPU Temp</div><div class="v">{{ fmtTemp(result.sections.tool1.cpu_temp_max) }}</div></div>
            </div>
            <div v-if="result.sections.tool1.per_computer?.length" class="table-wrap" style="border: 1px solid var(--line); border-radius: 9px">
              <table class="data">
                <thead>
                  <tr><th>Computer</th><th class="num">Runtime</th><th class="num">Avg Power</th><th class="num">Energy</th><th class="num">Cost</th></tr>
                </thead>
                <tbody>
                  <tr v-for="pc in result.sections.tool1.per_computer" :key="pc.agent_id">
                    <td><strong>{{ pc.name }}</strong> <span class="faint">({{ pc.hostname }})</span></td>
                    <td class="num faint">{{ fmtDuration(pc.runtime_seconds) }}</td>
                    <td class="num">{{ fmtW(pc.power_mean_w) }}</td>
                    <td class="num" style="font-weight: 700">{{ fmtEnergy(pc.total_kwh) }}</td>
                    <td class="num" style="color: var(--accent-ink)">{{ money(pc.cost, result.sections.tool1.currency) }}</td>
                  </tr>
                </tbody>
              </table>
            </div>
          </section>

          <!-- Tool 2 Section -->
          <section v-if="result.sections.tool2">
            <div class="label mb">Tool 2 · Logs ({{ fmtNumber(result.sections.tool2.total_logs) }} recorded)</div>
            <div class="inline wrap mb" style="gap: 8px">
              <span v-for="(count, sev) in result.sections.tool2.by_severity" :key="sev" class="badge" :class="`badge-${sev}`">
                {{ sev }}: {{ fmtNumber(count) }}
              </span>
              <span v-if="!Object.keys(result.sections.tool2.by_severity).length" class="faint">No log events in range.</span>
            </div>
            <div v-if="result.sections.tool2.highlights.length" class="table-wrap" style="border: 1px solid var(--line); border-radius: 9px">
              <table class="data">
                <thead><tr><th>Time</th><th>Severity</th><th>Endpoint</th><th>Source</th><th>Message</th></tr></thead>
                <tbody>
                  <tr v-for="l in result.sections.tool2.highlights.slice(0, 8)" :key="l.id">
                    <td class="mono faint nowrap">{{ fmtDateTime(l.ts) }}</td>
                    <td><SeverityBadge :severity="l.severity" /></td>
                    <td>{{ l.agent_name || 'system' }}</td>
                    <td class="mono faint">{{ l.source }}</td>
                    <td class="mono" style="max-width: 480px"><div class="truncate">{{ l.message }}</div></td>
                  </tr>
                </tbody>
              </table>
            </div>
          </section>

          <!-- Tool 3 Section -->
          <section v-if="result.sections.tool3">
            <div class="label mb">Tool 3 · Computer Inventory</div>
            <div class="grid cols-4 mb">
              <div class="mini-stat"><div class="k">Computers</div><div class="v">{{ result.sections.tool3.online }} / {{ result.sections.tool3.total }} online</div></div>
              <div class="mini-stat"><div class="k">OS Split</div><div class="v">{{ result.sections.tool3.linux }} Linux · {{ result.sections.tool3.windows }} Win</div></div>
              <div class="mini-stat"><div class="k">Total RAM</div><div class="v">{{ result.sections.tool3.total_ram_bytes ? fmtBytes(result.sections.tool3.total_ram_bytes, 0) : '—' }}</div></div>
              <div class="mini-stat"><div class="k">Total Storage</div><div class="v">{{ result.sections.tool3.total_disk_bytes ? fmtBytes(result.sections.tool3.total_disk_bytes, 0) : '—' }}</div></div>
            </div>
            <div v-if="result.sections.tool3.computers.length" class="table-wrap" style="border: 1px solid var(--line); border-radius: 9px">
              <table class="data">
                <thead><tr><th>Computer</th><th>OS</th><th>RAM</th><th>Storage</th><th>Status</th></tr></thead>
                <tbody>
                  <tr v-for="c in result.sections.tool3.computers" :key="c.id">
                    <td><strong>{{ c.name }}</strong> <span class="faint">({{ c.hostname }})</span></td>
                    <td style="text-transform: capitalize">{{ c.os }} · {{ c.arch }}</td>
                    <td class="num">{{ c.mem_total ? fmtBytes(c.mem_total, 0) : '—' }}</td>
                    <td class="num">{{ c.disk_total ? fmtBytes(c.disk_total, 0) : '—' }}</td>
                    <td><span class="badge" :class="c.online ? 'badge-good' : 'badge-warning'">{{ c.online ? 'online' : 'offline' }}</span></td>
                  </tr>
                </tbody>
              </table>
            </div>
          </section>

          <!-- Tool 4 Section -->
          <section v-if="result.sections.tool4">
            <div class="label mb">Tool 4 · Remote &amp; Software</div>
            <div class="grid cols-3">
              <div class="mini-stat"><div class="k">Software Packages</div><div class="v">{{ fmtNumber(result.sections.tool4.packages) }}</div></div>
              <div class="mini-stat"><div class="k">Deployment Jobs</div><div class="v">{{ fmtNumber(result.sections.tool4.deployments_total) }}</div></div>
              <div class="mini-stat"><div class="k">Remote Actions</div><div class="v">{{ fmtNumber(result.sections.tool4.remote_actions) }}</div></div>
            </div>
          </section>

          <!-- Tool 5 Section -->
          <section v-if="result.sections.tool5">
            <div class="label mb">Tool 5 · Alerting</div>
            <div class="grid cols-4">
              <div class="mini-stat"><div class="k">Alerts in Window</div><div class="v">{{ fmtNumber(result.sections.tool5.total_alerts) }}</div></div>
              <div class="mini-stat"><div class="k">Open</div><div class="v">{{ fmtNumber(result.sections.tool5.by_status.open || 0) }}</div></div>
              <div class="mini-stat"><div class="k">Resolved</div><div class="v">{{ fmtNumber(result.sections.tool5.by_status.resolved || 0) }}</div></div>
              <div class="mini-stat"><div class="k">Active Rules</div><div class="v">{{ result.sections.tool5.rules_enabled }} / {{ result.sections.tool5.rules_total }}</div></div>
            </div>
          </section>
        </div>
      </div>
    </div>

    <Modal :open="showModal" :title="editing ? 'Edit custom report' : 'Create custom report'" subtitle="Choose which tools and endpoints to include." width="580px" @close="showModal = false">
      <div class="form-grid">
        <div class="field">
          <label class="label">Report name</label>
          <input v-model="form.name" class="input" placeholder="e.g. Weekly Executive Security Report" />
        </div>
        <div class="field">
          <label class="label">Description (optional)</label>
          <input v-model="form.description" class="input" placeholder="Summary of hardware, security logs and alerts" />
        </div>
        <div class="field">
          <label class="label">Time range</label>
          <div class="range-pills">
            <button v-for="r in [{ h: 24, l: '24H' }, { h: 168, l: '7D' }, { h: 720, l: '30D' }, { h: 2160, l: '90D' }]" :key="r.h" type="button" class="range-pill" :class="{ active: form.hours === r.h }" @click="form.hours = r.h">{{ r.l }}</button>
          </div>
        </div>
        <div class="field">
          <label class="label">Data sources (from any tool)</label>
          <div style="display: grid; gap: 6px">
            <label v-for="s in SOURCE_OPTIONS" :key="s.key" class="check">
              <input type="checkbox" :checked="form.sources.includes(s.key)" @change="toggleSource(s.key)" />
              <span style="color: var(--text)">{{ s.label }}</span>
            </label>
          </div>
        </div>
        <div v-if="agents.length" class="field">
          <label class="label">Endpoints (leave unchecked for all)</label>
          <div class="inline wrap" style="gap: 6px">
            <button
              v-for="a in agents"
              :key="a.id"
              type="button"
              class="chip"
              :class="{ active: form.agent_ids.includes(a.id) }"
              @click="toggleAgent(a.id)"
            >{{ a.name }}</button>
          </div>
        </div>
      </div>
      <template #footer>
        <button class="btn" @click="showModal = false">Cancel</button>
        <button class="btn btn-primary" :disabled="saving" @click="saveTemplate">{{ saving ? 'Saving…' : 'Save & run' }}</button>
      </template>
    </Modal>
  </div>
</template>
