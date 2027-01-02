<script setup lang="ts">
import { onBeforeUnmount, onMounted } from 'vue'
import Icon from './Icon.vue'
import { confirmState, resolveConfirm } from '../confirm'

function onKey(e: KeyboardEvent) {
  if (!confirmState.open) return
  if (e.key === 'Escape') {
    e.preventDefault()
    resolveConfirm(false)
  } else if (e.key === 'Enter') {
    const tag = (e.target as HTMLElement | null)?.tagName
    if (tag !== 'TEXTAREA') {
      e.preventDefault()
      resolveConfirm(true)
    }
  }
}

onMounted(() => window.addEventListener('keydown', onKey))
onBeforeUnmount(() => window.removeEventListener('keydown', onKey))
</script>

<template>
  <Teleport to="body">
    <Transition name="oe-confirm-fade">
      <div
        v-if="confirmState.open"
        class="oe-confirm-backdrop"
        role="dialog"
        aria-modal="true"
        :aria-label="confirmState.title"
        @mousedown.self="resolveConfirm(false)"
      >
        <div class="oe-confirm-card">
          <div class="oe-confirm-body">
            <div class="oe-confirm-icon" :class="`tone-${confirmState.tone}`">
              <Icon
                :name="confirmState.tone === 'primary' ? 'check' : confirmState.tone === 'danger' ? 'trash' : 'alert'"
                :size="20"
              />
            </div>
            <div class="oe-confirm-copy">
              <h3 class="oe-confirm-title">{{ confirmState.title }}</h3>
              <p class="oe-confirm-msg">{{ confirmState.message }}</p>
            </div>
          </div>
          <div class="oe-confirm-foot">
            <button type="button" class="btn" @click="resolveConfirm(false)">
              {{ confirmState.cancelText }}
            </button>
            <button
              type="button"
              class="btn"
              :class="
                confirmState.tone === 'danger'
                  ? 'btn-danger'
                  : confirmState.tone === 'warning'
                    ? 'oe-btn-warn'
                    : 'btn-primary'
              "
              @click="resolveConfirm(true)"
            >
              {{ confirmState.confirmText }}
            </button>
          </div>
        </div>
      </div>
    </Transition>
  </Teleport>
</template>
