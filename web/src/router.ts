import { createRouter, createWebHistory } from 'vue-router'
import { isAuthed } from './session'

const router = createRouter({
  history: createWebHistory(),
  scrollBehavior: () => ({ top: 0 }),
  routes: [
    {
      path: '/login',
      name: 'login',
      component: () => import('./views/LoginView.vue'),
      meta: { bare: true, title: 'Sign in' },
    },
    {
      path: '/setup',
      name: 'setup',
      component: () => import('./views/SetupView.vue'),
      meta: { bare: true, title: 'Initialize' },
    },
    {
      path: '/',
      name: 'hub',
      component: () => import('./views/HubView.vue'),
      meta: { title: 'Home' },
    },
    // Tool 1: Hardware & Energy (live enterprise table -> single computer monitor)
    {
      path: '/tools/hardware',
      name: 'tool1-hardware',
      component: () => import('./views/DashboardView.vue'),
      meta: { toolId: 'tool1', title: 'Tool 1 · Hardware & Energy' },
    },
    {
      path: '/tools/hardware/:id',
      name: 'tool1-computer',
      component: () => import('./views/ComputerMonitorView.vue'),
      meta: { toolId: 'tool1', title: 'Tool 1 · Computer Performance' },
    },
    // Tool 2: Logs
    {
      path: '/tools/logs',
      name: 'tool2-logs',
      component: () => import('./views/LogsView.vue'),
      meta: { toolId: 'tool2', title: 'Tool 2 · Logs' },
    },
    {
      path: '/tools/logs/templates',
      name: 'tool2-templates',
      component: () => import('./views/LogTemplatesView.vue'),
      meta: { toolId: 'tool2', title: 'Tool 2 · Log Templates' },
    },
    {
      path: '/tools/logs/ignores',
      name: 'tool2-ignores',
      component: () => import('./views/LogIgnoresView.vue'),
      meta: { toolId: 'tool2', title: 'Tool 2 · Log Ignore Rules' },
    },
    // Tool 3: Computer Inventory
    {
      path: '/tools/inventory',
      name: 'tool3-inventory',
      component: () => import('./views/InventoryView.vue'),
      meta: { toolId: 'tool3', title: 'Tool 3 · Computer Inventory' },
    },
    // Tool 4: Computer Remote & Software Deployment
    {
      path: '/tools/remote',
      name: 'tool4-remote',
      component: () => import('./views/RemoteView.vue'),
      meta: { toolId: 'tool4', title: 'Tool 4 · Remote Portal' },
    },
    {
      path: '/tools/remote/software',
      name: 'tool4-software',
      component: () => import('./views/SoftwareDeployView.vue'),
      meta: { toolId: 'tool4', title: 'Tool 4 · Software Deployment' },
    },
    {
      path: '/tools/remote/emergency',
      name: 'tool4-emergency',
      component: () => import('./views/EmergencyBroadcastView.vue'),
      meta: { toolId: 'tool4', title: 'Tool 4 · Emergency Broadcast' },
    },
    // Tool 5: Alerting Control Center
    {
      path: '/tools/alerting',
      name: 'tool5-inbox',
      component: () => import('./views/AlertsView.vue'),
      meta: { toolId: 'tool5', title: 'Tool 5 · Alerting' },
    },
    {
      path: '/tools/alerting/rules',
      name: 'tool5-rules',
      component: () => import('./views/AlertRulesView.vue'),
      meta: { toolId: 'tool5', title: 'Tool 5 · Alert Rules & Controls' },
    },
    {
      path: '/tools/alerting/channels',
      name: 'tool5-channels',
      component: () => import('./views/AlertChannelsView.vue'),
      meta: { toolId: 'tool5', title: 'Tool 5 · Alert Channels' },
    },
    // Tool 6: Reporting & Custom Dashboards
    {
      path: '/tools/reporting',
      name: 'tool6-reports',
      component: () => import('./views/ReportingView.vue'),
      meta: { toolId: 'tool6', title: 'Tool 6 · Reporting' },
    },
    {
      path: '/tools/reporting/energy',
      name: 'tool6-energy',
      component: () => import('./views/ReportsView.vue'),
      meta: { toolId: 'tool6', title: 'Tool 6 · Monthly Organization Energy' },
    },
    {
      path: '/tools/reporting/dashboards',
      name: 'tool6-dashboards',
      component: () => import('./views/CustomDashboardsView.vue'),
      meta: { toolId: 'tool6', title: 'Tool 6 · Custom Dashboards' },
    },
    // Tool 7: Device Map (Free OpenStreetMap + GPS/IP Last-Known Location)
    {
      path: '/tools/map',
      name: 'tool7-map',
      component: () => import('./views/MapView.vue'),
      meta: { toolId: 'tool7', title: 'Tool 7 · Device Map' },
    },
    // Shared System Pages
    {
      path: '/endpoints',
      name: 'endpoints',
      component: () => import('./views/AgentsView.vue'),
      meta: { title: 'Endpoints' },
    },
    {
      path: '/endpoints/:id',
      name: 'endpoint-detail',
      component: () => import('./views/AgentDetailView.vue'),
      meta: { title: 'Endpoint' },
    },
    {
      path: '/tasks',
      name: 'tasks',
      component: () => import('./views/TasksView.vue'),
      meta: { title: 'Tasks' },
    },
    {
      path: '/settings',
      name: 'settings',
      component: () => import('./views/SettingsView.vue'),
      meta: { title: 'Settings' },
    },
    // Redirects for legacy routes
    { path: '/tools/hardware/energy', redirect: '/tools/reporting/energy' },
    { path: '/tools/hardware/reports', redirect: '/tools/reporting/energy' },
    { path: '/tools/hardware/analysis', redirect: '/tools/hardware' },
    { path: '/tools/logs/alerts', redirect: '/tools/alerting' },
    { path: '/agents', redirect: '/endpoints' },
    { path: '/agents/:id', redirect: (to) => `/endpoints/${to.params.id}` },
    { path: '/logs', redirect: (to) => ({ path: '/tools/logs', query: to.query }) },
    { path: '/alerts', redirect: '/tools/alerting' },
    { path: '/analysis', redirect: '/tools/hardware' },
    { path: '/reports', redirect: '/tools/reporting/energy' },
    { path: '/:pathMatch(.*)*', redirect: '/' },
  ],
})

router.beforeEach((to) => {
  if (to.meta.bare) return true
  if (!isAuthed()) return { name: 'login', query: { redirect: to.fullPath } }
  return true
})

export default router
