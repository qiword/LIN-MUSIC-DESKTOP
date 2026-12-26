<template lang="pug">
material-modal(:show="modelValue" teleport="#view" width="360px" max-width="90%" @close="handleCloseModal" @after-enter="$refs.dom_input.focus()")
  main(:class="$style.main")
    h2 {{ $t('play_timeout') }}
    div(:class="$style.content")
      div(:class="[$style.row, $style.inputGroup]" @wheel.prevent="handleWheel")
        base-input(ref="dom_input" :model-value="time" :class="$style.input" type="text" inputmode="numeric" @update:model-value="handleTimeInput")
        p(:class="$style.inputLabel") {{ $t('play_timeout_unit') }}
      div(:class="$style.row")
        base-checkbox(id="play_timeout_end" :model-value="appSetting['player.waitPlayEndStop']" :label="$t('play_timeout_end')" @update:model-value="updateSetting({'player.waitPlayEndStop': $event})")
      div(:class="[$style.row, $style.tip, { [$style.show]: !!timeLabel }]")
        p {{ $t('play_timeout_tip', { time: timeLabel }) }}
    div(:class="$style.footer")
      base-btn(:class="$style.footerBtn" @click="handleCancel") {{ $t(timeLabel ? 'play_timeout_stop' : 'play_timeout_close') }}
      base-btn(:class="$style.footerBtn" @click="handleConfirm") {{ $t(timeLabel ? 'play_timeout_update' : 'play_timeout_confirm') }}
</template>

<script>
import { useTimeout, startTimeoutStop, stopTimeoutStop } from '@renderer/core/player/timeoutStop'
import { ref } from '@common/utils/vueTools'
import { appSetting, updateSetting } from '@renderer/store/setting'

const MAX_MIN = 1440

export default {
  props: {
    modelValue: {
      type: Boolean,
      default: false,
    },
  },
  emits: ['update:modelValue'],
  setup(props, { emit }) {
    const { timeLabel } = useTimeout()
    const time = ref(appSetting['player.waitPlayEndStopTime'])

    const handleCloseModal = () => {
      emit('update:modelValue', false)
    }
    const handleCancel = () => {
      if (timeLabel.value) {
        stopTimeoutStop()
      }
      handleCloseModal()
    }
    const handleTimeInput = (value) => {
      time.value = String(value ?? '').replace(/\D/g, '').slice(0, 4)
    }
    const handleWheel = (event) => {
      const step = event.deltaY < 0 ? 1 : event.deltaY > 0 ? -1 : 0
      if (!step) return
      const current = parseInt(String(time.value), 10)
      const base = Number.isFinite(current) && current > 0 ? current : 0
      const next = Math.min(MAX_MIN, Math.max(1, base + step))
      time.value = String(next)
    }
    const verify = () => {
      const text = String(time.value).trim()
      if (!/^\d+$/.test(text)) return ''
      let num = parseInt(text, 10)
      if (!Number.isFinite(num) || num < 1) return ''
      if (num > MAX_MIN) num = MAX_MIN
      time.value = String(num)
      return num
    }
    const handleConfirm = () => {
      const timeNum = verify()
      if (!timeNum) return
      if (appSetting['player.waitPlayEndStopTime'] != timeNum) updateSetting({ 'player.waitPlayEndStopTime': timeNum })
      startTimeoutStop(timeNum * 60)
      handleCloseModal()
    }
    return {
      appSetting,
      updateSetting,
      timeLabel,
      time,
      handleCloseModal,
      handleCancel,
      handleConfirm,
      handleTimeInput,
      handleWheel,
    }
  },
}
</script>


<style lang="less" module>
@import '@renderer/assets/styles/layout.less';

.main {
  box-sizing: border-box;
  width: 100%;
  max-width: none;
  min-width: 0;
  padding: 4px 24px 22px;
  display: flex;
  flex-flow: column nowrap;
  justify-content: center;
  min-height: 0;
  h2 {
    margin: 0;
    font-size: 17px;
    font-weight: 600;
    color: var(--color-font);
    line-height: 1.4;
    text-align: center;
  }
}
.content {
  padding-top: 14px;
  font-size: 14px;
}
.row {
  padding-top: 10px;
}
.inputGroup {
  display: flex;
  align-items: center;
  gap: 10px;
  padding-top: 0;

  .input {
    flex: 1 1 auto;
    min-width: 0;
    height: 40px;
    box-sizing: border-box;
    border-radius: 8px;
    padding: 0 14px;
    color: var(--color-font);
    font-size: 14px;
    font-weight: 500;
    background-color: var(--color-primary-background);
    transition: background-color .2s ease, box-shadow .2s ease;
    &:hover {
      background-color: var(--color-primary-background-hover);
    }
    &:focus {
      background-color: var(--color-primary-background-hover);
      box-shadow: 0 0 0 2px var(--color-primary-alpha-600);
    }
  }
}
.inputLabel {
  flex: none;
  margin-left: 0;
  font-size: 14px;
  color: var(--color-font-label);
}
.tip {
  display: none;
  margin-top: 2px;
  padding: 7px 10px;
  border-radius: 8px;
  background-color: var(--color-primary-background);
  color: var(--color-primary);
  font-size: 12px;
  line-height: 1.4;

  &.show {
    display: block;
  }
}
.footer {
  margin-top: 22px;
  display: flex;
  flex-flow: row nowrap;
  gap: 12px;
}
.footer .footerBtn {
  flex: 1 1 0;
  min-width: 0;
  height: 38px;
  line-height: 38px;
  padding: 0 12px;
  border-radius: 8px;
  font-size: 14px;
  font-weight: 500;
  width: auto;
  .mixin-ellipsis-1();
}
.footer .footerBtn + .footerBtn {
  margin-left: 0;
  background-color: var(--color-primary);
  color: #fff;
  &:hover {
    background-color: var(--color-primary-dark-100);
  }
  &:active {
    background-color: var(--color-primary-dark-200);
  }
}
.ruleLink {
  .mixin-ellipsis-1();
}

</style>
