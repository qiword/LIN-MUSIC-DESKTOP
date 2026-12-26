<template>
  <div :class="[$style.toolbar, { [$style.fullscreen]: isFullscreen }, appSetting['common.controlBtnPosition'] == 'left' ? $style.controlBtnLeft : $style.controlBtnRight]">
    <div :class="$style.left">
      <button type="button" :class="[$style.tbtn, $style.arrow]" aria-label="后退" ignore-tip @click="handleBack">‹</button>
      <button type="button" :class="[$style.tbtn, $style.arrow]" aria-label="前进" ignore-tip @click="handleForward">›</button>
      <SearchInput />
    </div>
    <div :class="$style.right">
      <button type="button" :class="$style.tbtn" :title="$t('theme_toggle')" :aria-label="$t('theme_toggle')" ignore-tip @click="handleToggleTheme">
        <svg viewBox="0 0 24 24" width="16" height="16"><path d="M8 3h8l1 3h3v3H4V6h3zM6 11h12l-1 10H7z" fill="none" stroke="currentColor" stroke-width="1.6" /></svg>
      </button>
      <span :class="$style.sep"></span>
      <div v-if="appSetting['common.controlBtnPosition'] == 'left'" :class="$style.logo">Lin Music</div>
      <ControlBtns v-else />
    </div>
  </div>
</template>

<script setup>
import { isFullscreen, themeId, themeShouldUseDarkColors } from '@renderer/store'
import { appSetting } from '@renderer/store/setting'
import { applyTheme, getThemes } from '@renderer/store/utils'
import { updateSetting } from '@renderer/core/capability/setting'
import { useRouter } from '@common/utils/vueRouter'
import ControlBtns from './ControlBtns.vue'
import SearchInput from './SearchInput.vue'

const router = useRouter()
const handleBack = () => {
  router.back()
}
const handleForward = () => {
  router.forward()
}

const handleToggleTheme = () => {
  getThemes((info) => {
    const lightId = appSetting['theme.lightId'] || 'green'
    const darkId = appSetting['theme.darkId'] || 'black'
    const isDark = themeId.value == 'auto' ? themeShouldUseDarkColors.value : themeId.value == darkId
    const nextId = isDark ? lightId : darkId
    themeId.value = nextId
    applyTheme(nextId, lightId, darkId, info.dataPath)
    void updateSetting({ 'theme.id': nextId })
  })
}

</script>


<style lang="less" module>
@import '@renderer/assets/styles/layout.less';

.toolbar {
  display: flex;
  height: 64px;
  align-items: center;
  justify-content: space-between;
  padding: 0 26px;
  -webkit-app-region: drag;
  z-index: 2;

  &.fullscreen {
    -webkit-app-region: no-drag;
    .logo {
      display: none;
    }
  }

  &.controlBtnLeft {
    .control {
      display: none;
    }
  }
}

.left, .right {
  display: flex;
  align-items: center;
}

.left {
  flex: 1 1 0;
  min-width: 0;
  gap: 8px;
}

.tbtn {
  border: none;
  background: transparent;
  color: var(--color-toolbar-btn);
  cursor: pointer;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  font-size: 20px;
  width: 30px;
  height: 30px;
  border-radius: 6px;
  flex: none;
  -webkit-app-region: no-drag;
  transition: background-color 0.2s ease-in-out;

  &:hover {
    background-color: var(--color-toolbar-btn-hover);
  }
}

.arrow {
  font-size: 26px;
  color: var(--color-toolbar-btn);
}

.right {
  gap: 8px;
  flex: none;
}

.sep {
  width: 1px;
  height: 18px;
  background-color: var(--color-toolbar-sep);
  margin: 0;
  flex: none;
}

.logo {
  box-sizing: border-box;
  padding: 0 0 0 7px;
  height: 64px;
  color: var(--color-brand-font);
  flex: none;
  text-align: center;
  line-height: 64px;
  font-size: 21px;
  font-weight: 700;
  letter-spacing: 1px;
  // -webkit-app-region: no-drag;
}

// 矮窗口（矮窗压缩时导航行高较小，工具栏同步压高一点）
@media (max-height: 480px) {
  .toolbar {
    height: 48px;
    min-height: 48px;
    padding: 0 16px;
  }
  .logo {
    height: 48px;
    line-height: 48px;
    font-size: 16px;
  }
  .tbtn {
    width: 24px;
    height: 24px;
  }
  .arrow {
    font-size: 22px;
  }
}

</style>
