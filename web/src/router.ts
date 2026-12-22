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
      name: 'dashboard',
      component: () => import('./views/DashboardView.vue'),
      meta: { title: 'Overview', subtitle: 'Fleet health, power and threats' },
    },
    {
      path: '/agents',
      name: 'agents',
      component: () => import('./views/AgentsView.vue'),
      meta: { title: 'Agents', subtitle: 'Fleet endpoints' },
    },
    {
      path: '/agents/:id',
      name: 'agent-detail',
      component: () => import('./views/AgentDetailView.vue'),
      meta: { title: 'Agent', subtitle: 'Endpoint telemetry' },
    },
    {
      path: '/logs',
      name: 'logs',
      component: () => import('./views/LogsView.vue'),
      meta: { title: 'Security & Logs', subtitle: 'Events and error intelligence' },
    },
    {
      path: '/alerts',
      name: 'alerts',
      component: () => import('./views/AlertsView.vue'),
      meta: { title: 'Alerts', subtitle: 'Threshold and threat notifications' },
    },
    {
      path: '/analysis',
      name: 'analysis',
      component: () => import('./views/AnalysisView.vue'),
      meta: { title: 'Analysis Studio', subtitle: 'Build custom telemetry graphs' },
    },
    {
      path: '/reports',
      name: 'reports',
      component: () => import('./views/ReportsView.vue'),
      meta: { title: 'Energy Reports', subtitle: 'Power consumption and cost' },
    },
    {
      path: '/settings',
      name: 'settings',
      component: () => import('./views/SettingsView.vue'),
      meta: { title: 'Settings', subtitle: 'Integrations, rules and deployment' },
    },
    { path: '/:pathMatch(.*)*', redirect: '/' },
  ],
})

router.beforeEach((to) => {
  if (to.meta.bare) return true
  if (!isAuthed()) return { name: 'login', query: { redirect: to.fullPath } }
  return true
})

export default router
