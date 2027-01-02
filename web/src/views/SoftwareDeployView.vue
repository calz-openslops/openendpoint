<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, reactive, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import Icon from '../components/Icon.vue'
import Modal from '../components/Modal.vue'
import ToolTabs from '../components/ToolTabs.vue'
import { api, apiUpload } from '../api'
import { toast } from '../toast'
import { confirmDialog } from '../confirm'
import { onLive } from '../live'
import { canOperate, isAdmin } from '../session'
import { findToolById } from '../tools'
import { fmtBytes, fmtDateTime, relative } from '../utils'
import type { Agent } from '../types'

interface SoftwarePackage {
  id: string
  name: string
  version: string
  os: string
  install_cmd: string
  notes: string
  created_by: string
  created_at: number
  source_type?: string
  filename?: string
  file_size?: number
  sha256?: string
  silent_args?: string
}

interface DeploymentJob {
  id: string
  package_id: string | null
  package_name: string
  agent_id: string | null
  agent_name: string | null
  agent_hostname: string | null
  status: string
  output: string
  created_by: string
  created_at: number
  updated_at: number
}

const route = useRoute()
const router = useRouter()
const toolTabs = findToolById('tool4')?.tabs || []
const admin = computed(() => isAdmin())
const operator = computed(() => canOperate())

const packages = ref<SoftwarePackage[]>([])
const jobs = ref<DeploymentJob[]>([])
const computers = ref<Agent[]>([])
const loading = ref(true)

// Add Command / URL Package Modal
const showNewPkg = ref(false)
const savingPkg = ref(false)
const pkgForm = reactive({
  name: '',
  version: '1.0.0',
  os: 'windows',
  install_cmd: '',
  notes: '',
})

// Upload Direct Installer Modal (.msi, .exe, .deb, .sh, .ps1, .zip)
const SILENT_PRESETS = [
  { key: 'auto', label: 'Auto-detect silent flags (Recommended)', flags: 'auto' },
  { key: 'inno', label: 'Inno Setup (.exe) — /VERYSILENT /NORESTART', flags: '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP-' },
  { key: 'nsis', label: 'NSIS (.exe) — /S', flags: '/S' },
  { key: 'wix', label: 'WiX / .NET / MSI Bootstrapper — /quiet /norestart', flags: '/quiet /norestart' },
  { key: 'installshield', label: 'InstallShield (.exe) — /s /v"/qn /norestart"', flags: '/s /v"/qn /norestart"' },
  { key: 'msi', label: 'MSI Package (.msi) — /qn /norestart', flags: '/qn /norestart' },
  { key: 'custom', label: 'Custom flags…', flags: '' },
]
const showUpload = ref(false)
const uploading = ref(false)
const uploadFile = ref<File | null>(null)
const uploadSilentPreset = ref('auto')
const deployAfterUpload = ref(false)
const uploadForm = reactive({
  name: '',
  version: '1.0.0',
  os: 'windows',
  silent_args: '',
  notes: '',
})
const inspectingJob = ref<DeploymentJob | null>(null)

// Deploy Modal (supports specific target computer or multi-select)
const showDeploy = ref(false)
const deployPkg = ref<SoftwarePackage | null>(null)
const selectedAgents = ref<string[]>([])
const targetSearch = ref('')
const deploying = ref(false)

const preselectedAgentId = computed(() =>
  typeof route.query.agent_id === 'string' ? route.query.agent_id : '',
)
const preselectedAgent = computed(() =>
  computers.value.find((c) => c.id === preselectedAgentId.value) || null,
)

let offLive: (() => void) | undefined

const eligibleComputers = computed(() => {
  const os = deployPkg.value?.os || 'any'
  const q = targetSearch.value.trim().toLowerCase()
  return computers.value.filter((c) => {
    const osOk = os === 'any' || c.os.toLowerCase() === os
    const qOk =
      !q ||
      c.name.toLowerCase().includes(q) ||
      c.hostname.toLowerCase().includes(q) ||
      (c.location || '').toLowerCase().includes(q) ||
      (c.department || '').toLowerCase().includes(q)
    return osOk && qOk
  })
})

async function load(quiet = false) {
  if (!quiet) loading.value = true
  try {
    const [p, j, f] = await Promise.all([
      api<{ packages: SoftwarePackage[] }>('/remote/packages'),
      api<{ jobs: DeploymentJob[] }>('/remote/deployments'),
      api<{ agents: Agent[] }>('/agents'),
    ])
    packages.value = p.packages
    jobs.value = j.jobs
    computers.value = f.agents
  } catch (e: any) {
    if (!quiet) toast(e?.message || 'Failed to load software deployment data', 'error')
  } finally {
    loading.value = false
  }
}

function openNewPkg() {
  pkgForm.name = ''
  pkgForm.version = '1.0.0'
  pkgForm.os = 'windows'
  pkgForm.install_cmd = ''
  pkgForm.notes = ''
  showNewPkg.value = true
}

async function createPackage() {
  if (!pkgForm.name.trim() || !pkgForm.install_cmd.trim()) {
    toast('Package name and install command are required', 'error')
    return
  }
  savingPkg.value = true
  try {
    await api('/remote/packages', { method: 'POST', body: { ...pkgForm } })
    toast('Package added')
    showNewPkg.value = false
    load()
  } catch (e: any) {
    toast(e?.message || 'Failed to create package', 'error')
  } finally {
    savingPkg.value = false
  }
}

function openUpload(deployImmediately = false) {
  uploadFile.value = null
  uploadSilentPreset.value = 'auto'
  deployAfterUpload.value = deployImmediately || Boolean(preselectedAgent.value)
  uploadForm.name = ''
  uploadForm.version = '1.0.0'
  uploadForm.os = preselectedAgent.value ? preselectedAgent.value.os.toLowerCase() : 'windows'
  uploadForm.silent_args = ''
  uploadForm.notes = ''
  showUpload.value = true
}

function onFileChange(e: Event) {
  const input = e.target as HTMLInputElement
  const f = input.files?.[0] || null
  uploadFile.value = f
  if (f && !uploadForm.name.trim()) {
    uploadForm.name = f.name.replace(/\.[^.]+$/, '')
  }
  if (f) {
    const lower = f.name.toLowerCase()
    if (lower.endsWith('.deb') || lower.endsWith('.rpm') || lower.endsWith('.sh')) {
      uploadForm.os = 'linux'
    } else if (lower.endsWith('.msi') || lower.endsWith('.exe') || lower.endsWith('.ps1')) {
      uploadForm.os = 'windows'
    }
    if (lower.endsWith('.msi')) {
      uploadSilentPreset.value = 'msi'
    }
  }
}

async function submitUpload() {
  if (!uploadFile.value) {
    toast('Choose an installer file first', 'error')
    return
  }
  uploading.value = true
  try {
    const preset = SILENT_PRESETS.find((p) => p.key === uploadSilentPreset.value)
    const silentFlags =
      uploadSilentPreset.value === 'custom'
        ? uploadForm.silent_args.trim()
        : (preset?.flags || 'auto')
    const fd = new FormData()
    fd.append('file', uploadFile.value)
    fd.append('name', uploadForm.name.trim() || uploadFile.value.name)
    fd.append('version', uploadForm.version.trim() || '1.0.0')
    fd.append('os', uploadForm.os)
    fd.append('silent_args', silentFlags)
    fd.append('notes', uploadForm.notes.trim())
    const uploaded = await apiUpload<{ id: string }>('/remote/packages/upload', fd)
    if (deployAfterUpload.value && preselectedAgent.value && uploaded?.id) {
      await api('/remote/deployments', {
        method: 'POST',
        body: { package_id: uploaded.id, agent_ids: [preselectedAgent.value.id] },
      })
      toast(`Installer uploaded and silent deployment queued for ${preselectedAgent.value.name}`)
    } else {
      toast('Installer uploaded and ready to deploy via agent')
    }
    showUpload.value = false
    load()
  } catch (e: any) {
    toast(e?.message || 'Upload failed', 'error')
  } finally {
    uploading.value = false
  }
}

async function retryJob(job: DeploymentJob) {
  if (!job.package_id || !job.agent_id) return
  try {
    await api('/remote/deployments', {
      method: 'POST',
      body: { package_id: job.package_id, agent_ids: [job.agent_id] },
    })
    toast(`Re-queued ${job.package_name}`)
    load()
  } catch (e: any) {
    toast(e?.message || 'Retry failed', 'error')
  }
}

async function deletePackage(pkg: SoftwarePackage) {
  const ok = await confirmDialog({
    title: 'Delete Software Package',
    message: `Delete package "${pkg.name}" from the deployment library?`,
    confirmText: 'Delete Package',
    tone: 'danger',
  })
  if (!ok) return
  try {
    await api(`/remote/packages/${pkg.id}`, { method: 'DELETE' })
    toast('Package deleted')
    load()
  } catch (e: any) {
    toast(e?.message || 'Delete failed', 'error')
  }
}

function openDeploy(pkg: SoftwarePackage) {
  deployPkg.value = pkg
  targetSearch.value = ''
  selectedAgents.value = preselectedAgentId.value ? [preselectedAgentId.value] : []
  showDeploy.value = true
}

function toggleTarget(id: string) {
  selectedAgents.value = selectedAgents.value.includes(id)
    ? selectedAgents.value.filter((x) => x !== id)
    : [...selectedAgents.value, id]
}

function selectAllEligible() {
  selectedAgents.value = eligibleComputers.value.map((c) => c.id)
}

async function submitDeploy() {
  if (!deployPkg.value || !selectedAgents.value.length) {
    toast('Select at least one computer', 'error')
    return
  }
  deploying.value = true
  try {
    await api('/remote/deployments', {
      method: 'POST',
      body: { package_id: deployPkg.value.id, agent_ids: selectedAgents.value },
    })
    toast(`Deployment queued for ${selectedAgents.value.length} computer(s)`)
    showDeploy.value = false
    load()
  } catch (e: any) {
    toast(e?.message || 'Deployment failed', 'error')
  } finally {
    deploying.value = false
  }
}

async function cancelJob(job: DeploymentJob) {
  try {
    await api(`/remote/deployments/${job.id}/cancel`, { method: 'POST' })
    toast('Deployment cancelled')
    load()
  } catch (e: any) {
    toast(e?.message || 'Cancel failed', 'error')
  }
}

function statusClass(status: string) {
  if (status === 'succeeded') return 'badge-good'
  if (status === 'failed') return 'badge-critical'
  if (status === 'running') return 'badge-info'
  if (status === 'queued') return 'badge-warning'
  return 'badge-neutral'
}

onMounted(() => {
  load(false)
  offLive = onLive((event) => {
    if (event.type === 'deployments_changed') load(true)
  })
})

onBeforeUnmount(() => offLive?.())
</script>

<template>
  <div>
    <div class="page-head">
      <div>
        <h1 class="page-title">Software Deployment</h1>
        <p class="page-sub">Upload installers or define commands and push software directly to any computer via the agent.</p>
      </div>
      <div class="page-actions">
        <button class="btn" @click="load(true)"><Icon name="refresh" :size="15" /> Refresh</button>
        <button v-if="admin" class="btn" @click="openNewPkg">
          <Icon name="terminal" :size="15" /> Add Command
        </button>
        <button v-if="admin" class="btn btn-primary" @click="openUpload()">
          <Icon name="upload" :size="15" /> Upload Installer
        </button>
      </div>
    </div>

    <ToolTabs :tabs="toolTabs" />

    <!-- Target Computer Highlight Banner when navigated from Remote Portal -->
    <div v-if="preselectedAgent" class="card mb" style="padding: 12px 16px; border-color: var(--primary-ink)">
      <div class="between wrap" style="gap: 10px">
        <div class="inline wrap">
          <span class="badge badge-info">Target Computer</span>
          <strong>{{ preselectedAgent.name }}</strong>
          <span class="faint">({{ preselectedAgent.hostname }} · {{ preselectedAgent.os }})</span>
        </div>
        <div class="inline" style="gap: 8px">
          <button v-if="admin" class="btn btn-sm btn-primary" @click="openUpload(true)">
            <Icon name="upload" :size="13" /> Upload &amp; Deploy .exe Now
          </button>
          <button class="btn btn-sm" @click="router.replace('/tools/remote/software')">Clear target</button>
        </div>
      </div>
    </div>

    <div class="card flush mb">
      <div class="card-head" style="padding-bottom: 12px">
        <div>
          <h3 class="card-title">Software Library</h3>
          <p class="card-sub">Uploaded installers (.msi, .exe, .deb, .ps1) and silent install commands</p>
        </div>
      </div>
      <div class="table-wrap">
        <table class="data">
          <thead>
            <tr>
              <th>Package</th>
              <th>Source</th>
              <th>Target OS</th>
              <th>Install Command / File</th>
              <th>Added</th>
              <th class="right">Actions</th>
            </tr>
          </thead>
          <tbody>
            <tr v-if="loading">
              <td colspan="6"><div class="empty"><span class="spinner"></span> Loading packages…</div></td>
            </tr>
            <tr v-else-if="!packages.length">
              <td colspan="6">
                <div class="empty">
                  <Icon name="box" />
                  <div style="font-weight: 600; color: var(--text)">No software packages yet</div>
                  <p style="max-width: 440px; margin: 6px auto 14px">
                    Upload an installer file (`.msi`, `.exe`, `.deb`, `.ps1`) or add a `winget` / silent command to deploy directly to any computer.
                  </p>
                  <div v-if="admin" class="inline" style="justify-content: center; gap: 8px">
                    <button class="btn btn-primary btn-sm" @click="openUpload()"><Icon name="upload" :size="14" /> Upload Installer</button>
                    <button class="btn btn-sm" @click="openNewPkg">Add Command</button>
                  </div>
                </div>
              </td>
            </tr>
            <tr v-for="p in packages" :key="p.id">
              <td>
                <div class="cell-main">{{ p.name }} <span class="mono faint">v{{ p.version }}</span></div>
                <div v-if="p.notes" class="cell-sub">{{ p.notes }}</div>
              </td>
              <td>
                <span class="badge" :class="p.source_type === 'upload' ? 'badge-info' : 'badge-neutral'">
                  {{ p.source_type === 'upload' ? 'Uploaded File' : p.source_type === 'url' ? 'URL' : 'Command' }}
                </span>
                <div v-if="p.file_size" class="cell-sub mono">{{ fmtBytes(p.file_size, 1) }}</div>
              </td>
              <td><span class="badge badge-neutral" style="text-transform: capitalize">{{ p.os }}</span></td>
              <td class="mono muted" style="max-width: 360px">
                <div class="truncate" :title="p.install_cmd">{{ p.install_cmd }}</div>
                <div v-if="p.filename" class="cell-sub">{{ p.filename }}</div>
              </td>
              <td class="faint nowrap">{{ relative(p.created_at) }}</td>
              <td>
                <div class="cell-actions">
                  <button v-if="operator" class="btn btn-sm btn-primary" @click="openDeploy(p)">
                    <Icon name="play" :size="12" /> Deploy
                  </button>
                  <button v-if="admin" class="btn btn-icon btn-sm btn-danger" title="Delete" @click="deletePackage(p)">
                    <Icon name="trash" :size="13" />
                  </button>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>

    <div class="card flush">
      <div class="card-head" style="padding-bottom: 12px">
        <div>
          <h3 class="card-title">Deployment Queue &amp; History</h3>
          <p class="card-sub">Direct software deployment jobs pushed to endpoints</p>
        </div>
      </div>
      <div class="table-wrap">
        <table class="data">
          <thead>
            <tr>
              <th>Time</th>
              <th>Package</th>
              <th>Computer</th>
              <th>Status</th>
              <th>Operator</th>
              <th>Details</th>
              <th></th>
            </tr>
          </thead>
          <tbody>
            <tr v-if="!jobs.length">
              <td colspan="7"><div class="empty">No deployment jobs yet.</div></td>
            </tr>
            <tr v-for="j in jobs" :key="j.id">
              <td class="mono faint nowrap">{{ fmtDateTime(j.created_at) }}</td>
              <td class="cell-main">{{ j.package_name }}</td>
              <td>{{ j.agent_name || j.agent_hostname || 'Unknown' }}</td>
              <td><span class="badge" :class="statusClass(j.status)">{{ j.status }}</span></td>
              <td class="muted">{{ j.created_by }}</td>
              <td class="faint" style="max-width: 340px">
                <div class="truncate mono" style="font-size: 11.5px" :title="j.output">{{ j.output || '—' }}</div>
              </td>
              <td>
                <div class="cell-actions">
                  <button v-if="j.output" class="btn btn-sm" @click="inspectingJob = j">Output</button>
                  <button v-if="operator && j.status === 'failed' && j.package_id && j.agent_id" class="btn btn-sm" @click="retryJob(j)">Retry</button>
                  <button v-if="operator && j.status === 'queued'" class="btn btn-sm" @click="cancelJob(j)">Cancel</button>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>

    <!-- Upload Direct Installer Modal -->
    <Modal
      :open="showUpload"
      title="Upload Software Installer"
      subtitle="Upload .exe, .msi, .deb, .rpm, .ps1, .sh or .zip (up to 250 MB) for silent deployment via agent."
      width="560px"
      @close="showUpload = false"
    >
      <div class="form-grid">
        <div class="field">
          <label class="label">Installer file</label>
          <input type="file" class="input" @change="onFileChange" />
          <div v-if="uploadFile" class="faint mono mt-sm" style="font-size: 11.5px">
            {{ uploadFile.name }} · {{ fmtBytes(uploadFile.size, 1) }}
          </div>
        </div>
        <div class="form-row">
          <div class="field">
            <label class="label">Software name</label>
            <input v-model="uploadForm.name" class="input" placeholder="e.g. Company VPN Client" />
          </div>
          <div class="field">
            <label class="label">Version</label>
            <input v-model="uploadForm.version" class="input" placeholder="1.0.0" />
          </div>
        </div>
        <div class="form-row">
          <div class="field">
            <label class="label">Target OS</label>
            <select v-model="uploadForm.os" class="select">
              <option value="windows">Windows</option>
              <option value="linux">Linux</option>
              <option value="any">Any OS</option>
            </select>
          </div>
          <div class="field">
            <label class="label">Silent install mode</label>
            <select v-model="uploadSilentPreset" class="select">
              <option v-for="p in SILENT_PRESETS" :key="p.key" :value="p.key">{{ p.label }}</option>
            </select>
          </div>
        </div>
        <div v-if="uploadSilentPreset === 'custom'" class="field">
          <label class="label">Custom silent flags</label>
          <input v-model="uploadForm.silent_args" class="input mono" placeholder="/S  or  /VERYSILENT /NORESTART  or  /qn /norestart" />
        </div>
        <div class="field">
          <label class="label">Notes (optional)</label>
          <input v-model="uploadForm.notes" class="input" placeholder="Deployment notes…" />
        </div>
        <label v-if="preselectedAgent" class="check">
          <input v-model="deployAfterUpload" type="checkbox" />
          <span>Deploy silently to <strong>{{ preselectedAgent.name }}</strong> immediately after upload</span>
        </label>
      </div>
      <template #footer>
        <button class="btn" @click="showUpload = false">Cancel</button>
        <button class="btn btn-primary" :disabled="uploading || !uploadFile" @click="submitUpload">
          {{ uploading ? 'Uploading…' : deployAfterUpload && preselectedAgent ? `Upload & Deploy to ${preselectedAgent.name}` : 'Upload Package' }}
        </button>
      </template>
    </Modal>

    <!-- Add Command / Winget Modal -->
    <Modal :open="showNewPkg" title="Add software command" subtitle="Define a winget, choco, apt, or URL install command." width="560px" @close="showNewPkg = false">
      <div class="form-grid">
        <div class="form-row">
          <div class="field">
            <label class="label">Package name</label>
            <input v-model="pkgForm.name" class="input" placeholder="e.g. 7-Zip, WireGuard, Chrome" />
          </div>
          <div class="field">
            <label class="label">Version</label>
            <input v-model="pkgForm.version" class="input" placeholder="1.0.0" />
          </div>
        </div>
        <div class="field">
          <label class="label">Target OS</label>
          <select v-model="pkgForm.os" class="select">
            <option value="windows">Windows</option>
            <option value="linux">Linux</option>
            <option value="any">Any OS</option>
          </select>
        </div>
        <div class="field">
          <label class="label">Install command</label>
          <input
            v-model="pkgForm.install_cmd"
            class="input mono"
            placeholder="winget install --id 7zip.7zip -e --silent   or   apt-get install -y htop"
          />
        </div>
        <div class="field">
          <label class="label">Notes (optional)</label>
          <textarea v-model="pkgForm.notes" class="input" rows="2" placeholder="Silent flags or deployment notes…"></textarea>
        </div>
      </div>
      <template #footer>
        <button class="btn" @click="showNewPkg = false">Cancel</button>
        <button class="btn btn-primary" :disabled="savingPkg" @click="createPackage">
          {{ savingPkg ? 'Saving…' : 'Save package' }}
        </button>
      </template>
    </Modal>

    <!-- Direct Deploy Modal -->
    <Modal
      :open="showDeploy"
      :title="`Deploy ${deployPkg?.name || ''}`"
      :subtitle="`Pick the specific computer(s) to deploy to via agent (${deployPkg?.os || 'any'} OS)`"
      width="560px"
      @close="showDeploy = false"
    >
      <div class="form-grid">
        <div class="between wrap" style="gap: 8px">
          <div class="search-box" style="flex: 1">
            <Icon name="search" />
            <input v-model="targetSearch" class="input" placeholder="Filter computer, hostname, or department…" />
          </div>
          <button v-if="eligibleComputers.length" class="btn btn-sm" @click="selectAllEligible">Select all</button>
        </div>

        <div v-if="!eligibleComputers.length" class="empty" style="padding: 20px">
          No enrolled computers match target OS ({{ deployPkg?.os }}).
        </div>
        <div v-else style="display: flex; flex-direction: column; gap: 6px; max-height: 280px; overflow: auto">
          <label
            v-for="c in eligibleComputers"
            :key="c.id"
            class="check"
            style="padding: 8px 10px; border: 1px solid var(--line); border-radius: 8px; justify-content: space-between"
          >
            <span class="inline">
              <input type="checkbox" :checked="selectedAgents.includes(c.id)" @change="toggleTarget(c.id)" />
              <span style="color: var(--text); font-weight: 600">{{ c.name }}</span>
              <span class="faint">{{ c.hostname }}</span>
              <span v-if="c.department" class="badge badge-neutral">{{ c.department }}</span>
            </span>
            <span class="badge" :class="c.online ? 'badge-good' : 'badge-warning'">{{ c.online ? 'online' : 'offline' }}</span>
          </label>
        </div>
      </div>
      <template #footer>
        <button class="btn" @click="showDeploy = false">Cancel</button>
        <button class="btn btn-primary" :disabled="deploying || !selectedAgents.length" @click="submitDeploy">
          {{ deploying ? 'Queueing…' : `Deploy via Agent (${selectedAgents.length})` }}
        </button>
      </template>
    </Modal>

    <!-- Full Deployment Output Modal -->
    <Modal
      :open="Boolean(inspectingJob)"
      :title="inspectingJob ? `${inspectingJob.package_name} · ${inspectingJob.agent_name || inspectingJob.agent_hostname || ''}` : ''"
      :subtitle="inspectingJob ? `Status: ${inspectingJob.status} · ${fmtDateTime(inspectingJob.updated_at)}` : ''"
      width="620px"
      @close="inspectingJob = null"
    >
      <pre
        v-if="inspectingJob"
        class="mono"
        style="margin: 0; white-space: pre-wrap; word-break: break-word; font-size: 12px; padding: 12px; border-radius: 8px; background: var(--surface-2); border: 1px solid var(--line); max-height: 360px; overflow: auto"
      >{{ inspectingJob.output }}</pre>
      <template #footer>
        <button class="btn btn-primary" @click="inspectingJob = null">Close</button>
      </template>
    </Modal>
  </div>
</template>
