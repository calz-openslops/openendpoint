<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, reactive, ref } from 'vue'
import { RouterLink } from 'vue-router'
import Icon from '../components/Icon.vue'
import Modal from '../components/Modal.vue'
import StatCard from '../components/StatCard.vue'
import { api, downloadBlob } from '../api'
import { toast } from '../toast'
import { onLive } from '../live'
import { canOperate } from '../session'
import { fmtBytes, fmtDateTime, initials, relative } from '../utils'
import type { Agent, InventoryAutoRule, MacEntry, MonitorInfo, StorageDrive } from '../types'

const operator = computed(() => canOperate())
const computers = ref<Agent[]>([])
const rules = ref<InventoryAutoRule[]>([])
const loading = ref(true)

// Filters
const search = ref('')
const orgFilter = ref('')
const locFilter = ref('')
const deptFilter = ref('')
const statusFilter = ref<'all' | 'online' | 'offline'>('all')

// Bulk selection
const selectedIds = ref<string[]>([])

// Edit single asset modal
const showEdit = ref(false)
const editing = ref<Agent | null>(null)
const savingEdit = ref(false)
const editForm = reactive({
  organization: '',
  location: '',
  department: '',
  assigned_user: '',
  asset_tag: '',
  notes: '',
})

// Bulk assign modal
const showBulk = ref(false)
const savingBulk = ref(false)
const bulkForm = reactive({
  organization: '',
  location: '',
  department: '',
})

// Auto-assign rules modal
const showRules = ref(false)
const savingRule = ref(false)
const applyingRules = ref(false)
const ruleForm = reactive({
  name: '',
  match_field: 'hostname',
  match_value: '',
  organization: '',
  location: '',
  department: '',
})

let offLive: (() => void) | undefined
let refreshTimer: number | undefined

function macList(a: Agent): MacEntry[] {
  const raw = a.mac_addresses || []
  return raw
    .map((m) => (typeof m === 'string' ? { mac: m } : m))
    .filter((m) => m && m.mac)
}

function driveList(a: Agent): StorageDrive[] {
  return Array.isArray(a.storage_drives) ? a.storage_drives : []
}

function monitorList(a: Agent): MonitorInfo[] {
  return Array.isArray(a.monitors) ? a.monitors : []
}

function formatDriveLabel(d: StorageDrive) {
  const kind = d.kind || d.interface || 'Drive'
  const size = d.size_bytes ? fmtBytes(d.size_bytes, 0) : ''
  return [kind, size].filter(Boolean).join(' · ')
}

function formatMonitorLabel(m: MonitorInfo) {
  const name = m.name || 'Display'
  const port = m.port ? ` (${m.port})` : ''
  return `${name}${port}`
}

const organizations = computed(() =>
  Array.from(new Set(computers.value.map((c) => c.organization?.trim()).filter((v): v is string => Boolean(v)))).sort(),
)
const locations = computed(() =>
  Array.from(new Set(computers.value.map((c) => c.location?.trim()).filter((v): v is string => Boolean(v)))).sort(),
)
const departments = computed(() =>
  Array.from(new Set(computers.value.map((c) => c.department?.trim()).filter((v): v is string => Boolean(v)))).sort(),
)

const filtered = computed(() => {
  const q = search.value.trim().toLowerCase()
  return computers.value.filter((c) => {
    if (statusFilter.value === 'online' && !(c.online && !c.disabled)) return false
    if (statusFilter.value === 'offline' && (c.online && !c.disabled)) return false
    if (orgFilter.value && (c.organization || '') !== orgFilter.value) return false
    if (locFilter.value && (c.location || '') !== locFilter.value) return false
    if (deptFilter.value && (c.department || '') !== deptFilter.value) return false
    if (!q) return true
    const haystack = [
      c.name,
      c.hostname,
      c.os,
      c.organization,
      c.location,
      c.department,
      c.assigned_user,
      c.asset_tag,
      c.cpu_model,
      c.ram_detail,
      c.notes,
      ...macList(c).map((m) => m.mac),
      ...driveList(c).map((d) => `${d.kind || ''} ${d.model || ''}`),
      ...monitorList(c).map((m) => `${m.name || ''} ${m.port || ''}`),
    ]
      .filter(Boolean)
      .join(' ')
      .toLowerCase()
    return haystack.includes(q)
  })
})

const allVisibleSelected = computed(
  () => filtered.value.length > 0 && filtered.value.every((c) => selectedIds.value.includes(c.id)),
)

const onlineCount = computed(() => computers.value.filter((c) => c.online && !c.disabled).length)
const assignedCount = computed(() => computers.value.filter((c) => c.organization || c.location || c.department).length)
const totalRamBytes = computed(() => computers.value.reduce((acc, c) => acc + (c.mem_total || 0), 0))
const totalStorageBytes = computed(() => computers.value.reduce((acc, c) => acc + (c.disk_total || 0), 0))

async function load() {
  loading.value = true
  try {
    const [agRes, ruleRes] = await Promise.all([
      api<{ agents: Agent[] }>('/agents'),
      api<{ rules: InventoryAutoRule[] }>('/inventory/rules'),
    ])
    computers.value = agRes.agents
    rules.value = ruleRes.rules
  } catch (e: any) {
    toast(e?.message || 'Failed to load computer inventory', 'error')
  } finally {
    loading.value = false
  }
}

function toggleSelectAll() {
  if (allVisibleSelected.value) {
    selectedIds.value = []
  } else {
    selectedIds.value = filtered.value.map((c) => c.id)
  }
}

function toggleSelect(id: string) {
  selectedIds.value = selectedIds.value.includes(id)
    ? selectedIds.value.filter((x) => x !== id)
    : [...selectedIds.value, id]
}

function openEdit(c: Agent) {
  editing.value = c
  editForm.organization = c.organization || ''
  editForm.location = c.location || ''
  editForm.department = c.department || ''
  editForm.assigned_user = c.assigned_user || ''
  editForm.asset_tag = c.asset_tag || ''
  editForm.notes = c.notes || ''
  showEdit.value = true
}

async function saveEdit() {
  if (!editing.value) return
  savingEdit.value = true
  try {
    await api(`/agents/${editing.value.id}`, {
      method: 'PATCH',
      body: {
        organization: editForm.organization.trim(),
        location: editForm.location.trim(),
        department: editForm.department.trim(),
        assigned_user: editForm.assigned_user.trim(),
        asset_tag: editForm.asset_tag.trim(),
        notes: editForm.notes,
      },
    })
    showEdit.value = false
    toast('Inventory record updated')
    await load()
  } catch (e: any) {
    toast(e?.message || 'Save failed', 'error')
  } finally {
    savingEdit.value = false
  }
}

function openBulkAssign() {
  bulkForm.organization = ''
  bulkForm.location = ''
  bulkForm.department = ''
  showBulk.value = true
}

async function saveBulkAssign() {
  if (!selectedIds.value.length) return
  if (!bulkForm.organization.trim() && !bulkForm.location.trim() && !bulkForm.department.trim()) {
    toast('Enter at least one field to assign', 'error')
    return
  }
  savingBulk.value = true
  try {
    const body: Record<string, any> = { agent_ids: selectedIds.value }
    if (bulkForm.organization.trim()) body.organization = bulkForm.organization.trim()
    if (bulkForm.location.trim()) body.location = bulkForm.location.trim()
    if (bulkForm.department.trim()) body.department = bulkForm.department.trim()
    await api('/inventory/bulk-assign', { method: 'POST', body })
    showBulk.value = false
    selectedIds.value = []
    toast('Bulk assignment saved')
    await load()
  } catch (e: any) {
    toast(e?.message || 'Bulk assign failed', 'error')
  } finally {
    savingBulk.value = false
  }
}

async function createAutoRule() {
  if (!ruleForm.name.trim() || !ruleForm.match_value.trim()) {
    toast('Rule name and match value are required', 'error')
    return
  }
  savingRule.value = true
  try {
    await api('/inventory/rules', {
      method: 'POST',
      body: {
        name: ruleForm.name.trim(),
        match_field: ruleForm.match_field,
        match_value: ruleForm.match_value.trim(),
        organization: ruleForm.organization.trim(),
        location: ruleForm.location.trim(),
        department: ruleForm.department.trim(),
      },
    })
    ruleForm.name = ''
    ruleForm.match_value = ''
    ruleForm.organization = ''
    ruleForm.location = ''
    ruleForm.department = ''
    toast('Auto-assign rule added')
    await load()
  } catch (e: any) {
    toast(e?.message || 'Failed to add rule', 'error')
  } finally {
    savingRule.value = false
  }
}

async function toggleAutoRule(r: InventoryAutoRule) {
  try {
    await api(`/inventory/rules/${r.id}`, { method: 'PATCH', body: { enabled: !r.enabled } })
    r.enabled = !r.enabled
  } catch (e: any) {
    toast(e?.message || 'Update failed', 'error')
  }
}

async function deleteAutoRule(r: InventoryAutoRule) {
  try {
    await api(`/inventory/rules/${r.id}`, { method: 'DELETE' })
    toast('Rule deleted')
    await load()
  } catch (e: any) {
    toast(e?.message || 'Delete failed', 'error')
  }
}

async function applyAutoRulesNow() {
  applyingRules.value = true
  try {
    const res = await api<{ updated: number }>('/inventory/rules/apply', {
      method: 'POST',
      body: { overwrite: false },
    })
    toast(`Auto-assign rules applied (${res.updated} computer${res.updated === 1 ? '' : 's'} updated)`)
    await load()
  } catch (e: any) {
    toast(e?.message || 'Apply failed', 'error')
  } finally {
    applyingRules.value = false
  }
}

function clearFilters() {
  search.value = ''
  orgFilter.value = ''
  locFilter.value = ''
  deptFilter.value = ''
  statusFilter.value = 'all'
}

function exportCsv() {
  const header =
    'name,hostname,os,arch,organization,location,department,assigned_user,asset_tag,mac_addresses,cpu,ram,storage_drives,monitors,status,notes\n'
  const rows = filtered.value
    .map((c) =>
      [
        c.name,
        c.hostname,
        c.os,
        c.arch,
        c.organization || '',
        c.location || '',
        c.department || '',
        c.assigned_user || '',
        c.asset_tag || '',
        macList(c).map((m) => m.mac).join('; '),
        c.cpu_model || '',
        c.ram_detail || (c.mem_total ? fmtBytes(c.mem_total, 0) : ''),
        driveList(c).length
          ? driveList(c).map((d) => `${d.kind || 'Drive'} ${d.model || ''} ${d.size_bytes ? fmtBytes(d.size_bytes, 0) : ''}`.trim()).join('; ')
          : c.disk_total
            ? fmtBytes(c.disk_total, 0)
            : '',
        monitorList(c).map(formatMonitorLabel).join('; '),
        c.disabled ? 'disabled' : c.online ? 'online' : 'offline',
        c.notes || '',
      ]
        .map((v) => `"${String(v).replace(/"/g, '""')}"`)
        .join(','),
    )
    .join('\n')
  const blob = new Blob([header + rows + '\n'], { type: 'text/csv;charset=utf-8' })
  downloadBlob(blob, `openendpoint-inventory-${new Date().toISOString().slice(0, 10)}.csv`)
  toast('Inventory exported (CSV)')
}

onMounted(() => {
  load()
  offLive = onLive((event) => {
    if (['agent_seen', 'agent_enrolled', 'agent_updated', 'agent_deleted'].includes(event.type)) {
      clearTimeout(refreshTimer)
      refreshTimer = window.setTimeout(load, 1500)
    }
  })
})

onBeforeUnmount(() => {
  offLive?.()
  clearTimeout(refreshTimer)
})
</script>

<template>
  <div>
    <div class="page-head">
      <div>
        <h1 class="page-title">Computer Inventory</h1>
        <p class="page-sub">Hardware specs synced from endpoints alongside Organization, Location, and Department records.</p>
      </div>
      <div class="page-actions">
        <button class="btn" @click="showRules = true">
          <Icon name="sliders" :size="15" /> Auto-Assign Rules
          <span v-if="rules.length" class="badge badge-neutral" style="margin-left: 2px">{{ rules.length }}</span>
        </button>
        <button class="btn" @click="load"><Icon name="refresh" :size="15" /> Refresh</button>
        <button class="btn btn-primary" :disabled="!filtered.length" @click="exportCsv">
          <Icon name="download" :size="15" /> Export CSV
        </button>
      </div>
    </div>

    <div class="grid cols-4 mb">
      <StatCard
        label="Computers"
        :value="String(computers.length)"
        icon="box"
        :hint="`${onlineCount} online · ${computers.length - onlineCount} offline`"
      />
      <StatCard
        label="Assigned Assets"
        :value="`${assignedCount} / ${computers.length}`"
        icon="servers"
        :hint="`${organizations.length} orgs · ${departments.length} depts`"
      />
      <StatCard
        label="Total RAM"
        :value="totalRamBytes ? fmtBytes(totalRamBytes, 0) : '—'"
        icon="memory"
        hint="Across enrolled endpoints"
      />
      <StatCard
        label="Total Storage"
        :value="totalStorageBytes ? fmtBytes(totalStorageBytes, 0) : '—'"
        icon="database"
        hint="HDD / SSD / M.2 capacity"
      />
    </div>

    <div class="card flush">
      <div class="card-head" style="padding-bottom: 14px">
        <div class="toolbar" style="width: 100%">
          <div class="search-box">
            <Icon name="search" />
            <input v-model="search" class="input" placeholder="Search hostname, MAC, CPU, monitor, org, dept…" />
          </div>
          <select v-model="orgFilter" class="select" style="width: 150px">
            <option value="">All organizations</option>
            <option v-for="o in organizations" :key="o" :value="o">{{ o }}</option>
          </select>
          <select v-model="locFilter" class="select" style="width: 140px">
            <option value="">All locations</option>
            <option v-for="l in locations" :key="l" :value="l">{{ l }}</option>
          </select>
          <select v-model="deptFilter" class="select" style="width: 145px">
            <option value="">All departments</option>
            <option v-for="d in departments" :key="d" :value="d">{{ d }}</option>
          </select>
          <select v-model="statusFilter" class="select" style="width: 120px">
            <option value="all">All status</option>
            <option value="online">Online</option>
            <option value="offline">Offline</option>
          </select>
          <button
            v-if="search || orgFilter || locFilter || deptFilter || statusFilter !== 'all'"
            class="btn btn-sm"
            @click="clearFilters"
          >
            <Icon name="x" :size="13" /> Clear
          </button>
          <button
            v-if="operator && selectedIds.length"
            class="btn btn-sm btn-primary"
            style="margin-left: auto"
            @click="openBulkAssign"
          >
            Assign Org / Loc / Dept ({{ selectedIds.length }})
          </button>
          <span v-else class="faint" style="font-size: 12px; margin-left: auto">{{ filtered.length }} computers</span>
        </div>
      </div>

      <div class="table-wrap">
        <table class="data sheet-table">
          <thead>
            <tr>
              <th v-if="operator" style="width: 34px">
                <input type="checkbox" :checked="allVisibleSelected" @change="toggleSelectAll" />
              </th>
              <th>Hostname</th>
              <th>Organization / Location / Dept</th>
              <th>MAC Address</th>
              <th>CPU &amp; RAM</th>
              <th>Storage (HDD / SSD / M.2)</th>
              <th>Monitors (HDMI / DP / VGA)</th>
              <th class="right">Actions</th>
            </tr>
          </thead>
          <tbody>
            <tr v-if="loading">
              <td :colspan="operator ? 8 : 7"><div class="empty"><span class="spinner"></span> Loading inventory…</div></td>
            </tr>
            <tr v-else-if="!computers.length">
              <td :colspan="operator ? 8 : 7">
                <div class="empty">
                  <Icon name="box" />
                  <div style="font-weight: 600; color: var(--text)">No computers enrolled yet</div>
                  <p style="max-width: 480px; margin: 6px auto 14px">
                    When endpoints enroll and sync, hostname, MAC address, CPU, RAM, HDD/SSD/M.2 drives, and connected monitors (HDMI/DP/VGA) populate automatically. You can pre-configure <strong>Auto-Assign Rules</strong> for Organization, Location, and Department right now.
                  </p>
                  <div class="inline" style="justify-content: center; gap: 8px">
                    <button class="btn btn-sm" @click="showRules = true">Configure Auto-Assign Rules</button>
                    <RouterLink to="/endpoints" class="btn btn-primary btn-sm">Deploy Endpoint</RouterLink>
                  </div>
                </div>
              </td>
            </tr>
            <tr v-else-if="!filtered.length">
              <td :colspan="operator ? 8 : 7"><div class="empty">No computers match your filters.</div></td>
            </tr>
            <tr v-for="c in filtered" :key="c.id">
              <td v-if="operator">
                <input type="checkbox" :checked="selectedIds.includes(c.id)" @change="toggleSelect(c.id)" />
              </td>

              <!-- Hostname -->
              <td>
                <RouterLink :to="`/tools/hardware/${c.id}`" class="agent-cell" style="min-width: 0">
                  <div class="agent-avatar">{{ initials(c.name) }}</div>
                  <div style="min-width: 0">
                    <div class="cell-main truncate">
                      <span class="status-dot" :class="{ online: c.online && !c.disabled }" style="margin-right: 5px"></span>
                      {{ c.hostname || c.name }}
                    </div>
                    <div class="cell-sub">
                      <span v-if="c.name !== c.hostname">{{ c.name }} · </span>
                      <span style="text-transform: capitalize">{{ c.os }}</span> / {{ c.arch }}
                      <span v-if="c.asset_tag"> · #{{ c.asset_tag }}</span>
                    </div>
                  </div>
                </RouterLink>
              </td>

              <!-- Organization / Location / Department -->
              <td>
                <div v-if="c.organization || c.location || c.department" class="inline wrap" style="gap: 4px">
                  <span v-if="c.organization" class="badge badge-info">{{ c.organization }}</span>
                  <span v-if="c.location" class="badge badge-neutral">{{ c.location }}</span>
                  <span v-if="c.department" class="badge badge-good">{{ c.department }}</span>
                </div>
                <span v-else class="faint" style="font-size: 12px">Unassigned</span>
                <div v-if="c.assigned_user" class="cell-sub">User: {{ c.assigned_user }}</div>
              </td>

              <!-- MAC Address -->
              <td class="mono">
                <template v-if="macList(c).length">
                  <div style="font-size: 12px">{{ macList(c)[0].mac }}</div>
                  <div v-if="macList(c).length > 1" class="cell-sub">+{{ macList(c).length - 1 }} more NIC</div>
                </template>
                <span v-else class="faint">—</span>
              </td>

              <!-- CPU & RAM -->
              <td>
                <div class="cell-main" style="font-size: 12.5px; max-width: 220px">
                  <div class="truncate" :title="c.cpu_model || ''">{{ c.cpu_model || 'Awaiting sync' }}</div>
                </div>
                <div class="cell-sub mono">
                  RAM: {{ c.ram_detail || (c.mem_total ? fmtBytes(c.mem_total, 0) : '—') }}
                </div>
              </td>

              <!-- Storage (HDD / SSD / M.2) -->
              <td>
                <div v-if="driveList(c).length" class="inline wrap" style="gap: 4px">
                  <span v-for="(d, idx) in driveList(c).slice(0, 3)" :key="idx" class="badge badge-neutral mono" :title="d.model || ''">
                    {{ formatDriveLabel(d) }}
                  </span>
                  <span v-if="driveList(c).length > 3" class="faint" style="font-size: 11px">+{{ driveList(c).length - 3 }}</span>
                </div>
                <span v-else-if="c.disk_total" class="mono faint" style="font-size: 12px">{{ fmtBytes(c.disk_total, 0) }}</span>
                <span v-else class="faint">—</span>
              </td>

              <!-- Monitors (HDMI / VGA / DP) -->
              <td>
                <div v-if="monitorList(c).length" class="inline wrap" style="gap: 4px">
                  <span v-for="(m, idx) in monitorList(c).slice(0, 2)" :key="idx" class="badge badge-neutral" :title="m.resolution || ''">
                    {{ formatMonitorLabel(m) }}
                  </span>
                  <span v-if="monitorList(c).length > 2" class="faint" style="font-size: 11px">+{{ monitorList(c).length - 2 }}</span>
                </div>
                <span v-else class="faint">—</span>
              </td>

              <!-- Actions -->
              <td class="right nowrap">
                <button v-if="operator" class="btn btn-sm" @click="openEdit(c)">
                  <Icon name="edit" :size="13" /> Edit
                </button>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>

    <!-- Datalists for fast consistent entry -->
    <datalist id="inv-orgs"><option v-for="o in organizations" :key="o" :value="o" /></datalist>
    <datalist id="inv-locs"><option v-for="l in locations" :key="l" :value="l" /></datalist>
    <datalist id="inv-depts"><option v-for="d in departments" :key="d" :value="d" /></datalist>

    <!-- Edit Single Asset Modal -->
    <Modal
      :open="showEdit"
      :title="editing ? `Asset details · ${editing.hostname || editing.name}` : 'Asset details'"
      subtitle="Assign Organization, Location, and Department or view synced hardware specs."
      width="580px"
      @close="showEdit = false"
    >
      <div v-if="editing" class="form-grid">
        <div class="form-row-3">
          <div class="field">
            <label class="label">Organization</label>
            <input v-model="editForm.organization" list="inv-orgs" class="input" placeholder="e.g. Acme Corp" />
          </div>
          <div class="field">
            <label class="label">Location</label>
            <input v-model="editForm.location" list="inv-locs" class="input" placeholder="e.g. HQ Floor 2" />
          </div>
          <div class="field">
            <label class="label">Department</label>
            <input v-model="editForm.department" list="inv-depts" class="input" placeholder="e.g. Finance" />
          </div>
        </div>
        <div class="form-row">
          <div class="field">
            <label class="label">Assigned user (optional)</label>
            <input v-model="editForm.assigned_user" class="input" placeholder="Employee name" />
          </div>
          <div class="field">
            <label class="label">Asset tag (optional)</label>
            <input v-model="editForm.asset_tag" class="input mono" placeholder="e.g. IT-0042" />
          </div>
        </div>
        <div class="field">
          <label class="label">Notes</label>
          <textarea v-model="editForm.notes" class="input" rows="2" placeholder="Purchase date, warranty, desk number…"></textarea>
        </div>

        <div class="divider"></div>
        <div>
          <div class="between mb" style="margin-bottom: 8px">
            <span class="label" style="margin: 0">Synced Hardware Info</span>
            <span class="faint" style="font-size: 11px">
              {{ editing.inventory_synced_at ? `Synced ${relative(editing.inventory_synced_at)} (${fmtDateTime(editing.inventory_synced_at)})` : 'Waiting for agent hardware sync' }}
            </span>
          </div>
          <dl class="kv" style="grid-template-columns: 140px 1fr">
            <dt>CPU</dt><dd>{{ editing.cpu_model || '—' }}</dd>
            <dt>RAM</dt><dd>{{ editing.ram_detail || (editing.mem_total ? fmtBytes(editing.mem_total, 0) : '—') }}</dd>
            <dt>MAC Addresses</dt>
            <dd class="mono">{{ macList(editing).length ? macList(editing).map((m) => m.interface ? `${m.interface}: ${m.mac}` : m.mac).join(', ') : '—' }}</dd>
            <dt>Storage Drives</dt>
            <dd>{{ driveList(editing).length ? driveList(editing).map((d) => `${d.kind || 'Drive'} · ${d.model || ''} ${d.size_bytes ? `(${fmtBytes(d.size_bytes, 0)})` : ''}`).join('; ') : (editing.disk_total ? fmtBytes(editing.disk_total, 0) : '—') }}</dd>
            <dt>Monitors</dt>
            <dd>{{ monitorList(editing).length ? monitorList(editing).map((m) => `${formatMonitorLabel(m)}${m.resolution ? ` ${m.resolution}` : ''}`).join('; ') : '—' }}</dd>
          </dl>
        </div>
      </div>
      <template #footer>
        <button class="btn" @click="showEdit = false">Cancel</button>
        <button class="btn btn-primary" :disabled="savingEdit" @click="saveEdit">
          {{ savingEdit ? 'Saving…' : 'Save Asset' }}
        </button>
      </template>
    </Modal>

    <!-- Bulk Assign Modal -->
    <Modal
      :open="showBulk"
      :title="`Bulk assign (${selectedIds.length} computers)`"
      subtitle="Leave any field blank to keep its current value on each computer."
      width="480px"
      @close="showBulk = false"
    >
      <div class="form-grid">
        <div class="field">
          <label class="label">Organization</label>
          <input v-model="bulkForm.organization" list="inv-orgs" class="input" placeholder="e.g. Acme Corp" />
        </div>
        <div class="field">
          <label class="label">Location</label>
          <input v-model="bulkForm.location" list="inv-locs" class="input" placeholder="e.g. Building A" />
        </div>
        <div class="field">
          <label class="label">Department</label>
          <input v-model="bulkForm.department" list="inv-depts" class="input" placeholder="e.g. Engineering" />
        </div>
      </div>
      <template #footer>
        <button class="btn" @click="showBulk = false">Cancel</button>
        <button class="btn btn-primary" :disabled="savingBulk" @click="saveBulkAssign">
          {{ savingBulk ? 'Saving…' : 'Apply to Selected' }}
        </button>
      </template>
    </Modal>

    <!-- Auto-Assign Rules Modal -->
    <Modal
      :open="showRules"
      title="Inventory Auto-Assign Rules"
      subtitle="Automatically set Organization, Location, and Department when computers enroll or sync."
      width="680px"
      @close="showRules = false"
    >
      <div class="form-grid">
        <div v-if="operator" class="card" style="padding: 14px; background: var(--surface-2)">
          <div class="form-grid" style="gap: 10px">
            <div class="form-row-3">
              <div class="field">
                <label class="label">Rule name</label>
                <input v-model="ruleForm.name" class="input" placeholder="e.g. Finance PCs" />
              </div>
              <div class="field">
                <label class="label">Match field</label>
                <select v-model="ruleForm.match_field" class="select">
                  <option value="hostname">Hostname contains</option>
                  <option value="mac">MAC prefix / contains</option>
                  <option value="os">OS contains</option>
                  <option value="tag">Tag contains</option>
                </select>
              </div>
              <div class="field">
                <label class="label">Match text</label>
                <input v-model="ruleForm.match_value" class="input mono" placeholder="e.g. FIN-" />
              </div>
            </div>
            <div class="form-row-3">
              <div class="field">
                <label class="label">Set Organization</label>
                <input v-model="ruleForm.organization" list="inv-orgs" class="input" placeholder="Acme Corp" />
              </div>
              <div class="field">
                <label class="label">Set Location</label>
                <input v-model="ruleForm.location" list="inv-locs" class="input" placeholder="HQ Floor 3" />
              </div>
              <div class="field">
                <label class="label">Set Department</label>
                <input v-model="ruleForm.department" list="inv-depts" class="input" placeholder="Finance" />
              </div>
            </div>
            <div class="between">
              <span class="faint" style="font-size: 11.5px">Runs automatically on agent enroll/sync without overwriting manual edits.</span>
              <button class="btn btn-sm btn-primary" :disabled="savingRule" @click="createAutoRule">
                <Icon name="plus" :size="13" /> Add Rule
              </button>
            </div>
          </div>
        </div>

        <div class="table-wrap" style="border: 1px solid var(--line); border-radius: 9px">
          <table class="data">
            <thead>
              <tr><th>Rule</th><th>Condition</th><th>Assigns</th><th>Status</th><th v-if="operator"></th></tr>
            </thead>
            <tbody>
              <tr v-if="!rules.length">
                <td :colspan="operator ? 5 : 4"><div class="empty" style="padding: 18px">No auto-assign rules yet.</div></td>
              </tr>
              <tr v-for="r in rules" :key="r.id">
                <td class="cell-main">{{ r.name }}</td>
                <td class="mono faint">{{ r.match_field }} ~ "{{ r.match_value }}"</td>
                <td>
                  <div class="inline wrap" style="gap: 4px">
                    <span v-if="r.organization" class="badge badge-info">{{ r.organization }}</span>
                    <span v-if="r.location" class="badge badge-neutral">{{ r.location }}</span>
                    <span v-if="r.department" class="badge badge-good">{{ r.department }}</span>
                  </div>
                </td>
                <td>
                  <button class="btn btn-sm" :disabled="!operator" @click="toggleAutoRule(r)">
                    {{ r.enabled ? 'Active' : 'Paused' }}
                  </button>
                </td>
                <td v-if="operator" class="right">
                  <button class="btn btn-icon btn-sm btn-danger" title="Delete rule" @click="deleteAutoRule(r)">
                    <Icon name="trash" :size="13" />
                  </button>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </div>

      <template #footer>
        <button v-if="operator && rules.length" class="btn" :disabled="applyingRules" @click="applyAutoRulesNow">
          {{ applyingRules ? 'Applying…' : 'Run Rules Now' }}
        </button>
        <button class="btn btn-primary" @click="showRules = false">Done</button>
      </template>
    </Modal>
  </div>
</template>
