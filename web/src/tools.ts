export interface ToolTab {
  label: string
  path: string
}

export interface PlatformTool {
  id: 'tool1' | 'tool2' | 'tool3' | 'tool4' | 'tool5' | 'tool6' | 'tool7'
  code: string
  name: string
  shortName: string
  description: string
  icon: string
  tone: 'primary' | 'secondary' | 'accent' | 'info' | 'crit' | 'security'
  basePath: string
  badge?: boolean
  tabs?: ToolTab[]
}

export const PLATFORM_TOOLS: PlatformTool[] = [
  {
    id: 'tool1',
    code: 'Tool 1',
    name: 'Hardware & Energy',
    shortName: 'Hardware & Energy Monitor',
    description: 'Live fleet performance sheet (CPU, RAM, GPU, power, battery lifespan) with per-computer graphs.',
    icon: 'cpu',
    tone: 'primary',
    basePath: '/tools/hardware',
  },
  {
    id: 'tool2',
    code: 'Tool 2',
    name: 'Logs',
    shortName: 'Computer Logs',
    description: 'Search endpoint logs with built-in Windows security explanations, threat levels, and per-machine alert ignores.',
    icon: 'terminal',
    tone: 'secondary',
    basePath: '/tools/logs',
    tabs: [
      { label: 'Log Explorer', path: '/tools/logs' },
      { label: 'Log Templates', path: '/tools/logs/templates' },
      { label: 'Ignore Rules', path: '/tools/logs/ignores' },
    ],
  },
  {
    id: 'tool3',
    code: 'Tool 3',
    name: 'Computer Inventory',
    shortName: 'Computer Inventory',
    description: 'Hardware inventory (MAC, CPU, RAM, HDD/SSD/M.2, HDMI/VGA/DP monitors) with Organization, Location & Department.',
    icon: 'box',
    tone: 'accent',
    basePath: '/tools/inventory',
  },
  {
    id: 'tool4',
    code: 'Tool 4',
    name: 'Remote & Software',
    shortName: 'Remote Portal, Software & Emergency',
    description: 'PowerShell & Display Portal remote access, direct agent software deployment, and emergency screen takeover alerts.',
    icon: 'monitor',
    tone: 'info',
    basePath: '/tools/remote',
    tabs: [
      { label: 'Remote Portal', path: '/tools/remote' },
      { label: 'Software Deployment', path: '/tools/remote/software' },
      { label: 'Emergency Broadcast', path: '/tools/remote/emergency' },
    ],
  },
  {
    id: 'tool5',
    code: 'Tool 5',
    name: 'Alerting',
    shortName: 'Alerting Control Center',
    description: 'Enable or disable any alert across all tools, configure thresholds, and manage notification channels.',
    icon: 'bell',
    tone: 'crit',
    basePath: '/tools/alerting',
    badge: true,
    tabs: [
      { label: 'Alert Inbox', path: '/tools/alerting' },
      { label: 'Rules & Controls', path: '/tools/alerting/rules' },
      { label: 'Channels', path: '/tools/alerting/channels' },
    ],
  },
  {
    id: 'tool6',
    code: 'Tool 6',
    name: 'Reporting',
    shortName: 'Reports & Organization Energy',
    description: 'Generate monthly organization energy reports, custom multi-tool reports, and live dashboards.',
    icon: 'file',
    tone: 'security',
    basePath: '/tools/reporting',
    tabs: [
      { label: 'Reports', path: '/tools/reporting' },
      { label: 'Monthly Energy', path: '/tools/reporting/energy' },
      { label: 'Custom Dashboards', path: '/tools/reporting/dashboards' },
    ],
  },
  {
    id: 'tool7',
    code: 'Tool 7',
    name: 'Device Map',
    shortName: 'Last Location Map',
    description: 'Free OpenStreetMap last-known device location map (GPS + IP geolocation), movement trail, and missing-device alerts.',
    icon: 'mapPin',
    tone: 'accent',
    basePath: '/tools/map',
  },
]

export function findToolById(id: string | undefined): PlatformTool | undefined {
  return PLATFORM_TOOLS.find((t) => t.id === id)
}
