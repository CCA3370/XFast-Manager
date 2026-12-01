<script setup lang="ts">
import { useId } from 'vue'
import { useI18n } from 'vue-i18n'

defineProps<{ disabled?: boolean; compact?: boolean }>()
const preference = defineModel<number>({ required: true })
const { t } = useI18n()
const id = useId()
const levels = ['shortest', 'preferDistance', 'balanced', 'preferAirways', 'airways'] as const
</script>

<template>
  <div
    :class="
      compact
        ? 'grid gap-x-5 gap-y-1 sm:grid-cols-[auto_minmax(10rem,1fr)] sm:items-center'
        : 'space-y-3'
    "
  >
    <div class="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
      <label :for="id" class="text-sm font-semibold">{{ t('flightPlanner.preference') }}</label>
      <output :for="id" class="text-xs font-semibold text-blue-700 dark:text-blue-300">
        {{ t('flightPlanner.' + levels[preference]) }} · {{ preference + 1 }}/5
      </output>
    </div>
    <div class="space-y-1">
      <input
        :id="id"
        v-model.number="preference"
        :disabled="disabled"
        type="range"
        min="0"
        max="4"
        step="1"
        :list="id + '-levels'"
        :aria-valuetext="t('flightPlanner.' + levels[preference])"
        :aria-describedby="compact ? undefined : id + '-hint'"
        class="block h-4 w-full cursor-pointer accent-blue-600"
      />
      <datalist :id="id + '-levels'">
        <option v-for="(_, i) in levels" :key="i" :value="i" />
      </datalist>
      <div class="flex justify-between gap-3 text-xs text-gray-600 dark:text-gray-400">
        <span>{{ t('flightPlanner.shortest') }}</span
        ><span>{{ t('flightPlanner.airways') }}</span>
      </div>
    </div>
    <p v-if="!compact" :id="id + '-hint'" class="text-sm text-gray-600 dark:text-gray-400">
      {{ t('flightPlanner.preferenceHint') }}
    </p>
  </div>
</template>
