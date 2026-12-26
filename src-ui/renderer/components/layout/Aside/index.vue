<template>
  <div :class="[$style.aside, { [$style.fullscreen]: isFullscreen }]">
    <div v-if="appSetting['common.controlBtnPosition'] == 'left'" :class="$style.controlBar">
      <ControlBtns />
    </div>
    <div v-if="appSetting['common.controlBtnPosition'] != 'left'" :class="$style.brand">
      <span :class="$style.brandName">Lin Music</span>
    </div>
    <NavBar />
  </div>
</template>

<script setup>
import { isFullscreen } from '@renderer/store'
import { appSetting } from '@renderer/store/setting'

import ControlBtns from '../Toolbar/ControlBtns.vue'
import NavBar from './NavBar.vue'

</script>


<style lang="less" module>
@import '@renderer/assets/styles/layout.less';

.aside {
  // QQ音乐风格左侧栏：浅灰底 + 分组导航（见 NavBar.vue）
  background-color: var(--color-aside-background);
  transition: @transition-normal;
  transition-property: background-color;
  -webkit-app-region: drag;
  -webkit-user-select: none;
  display: flex;
  flex-flow: column nowrap;
  overflow: hidden;

  &.fullscreen {
    -webkit-app-region: no-drag;
    .brand {
      display: none;
    }
    .controlBar {
      display: none;
    }
  }
}

.controlBar {
  box-sizing: border-box;
  flex: none;
  width: 100%;
  height: 64px;
  padding: 0 12px;
  display: flex;
  align-items: center;
  -webkit-app-region: no-drag;
}

.brand {
  box-sizing: border-box;
  flex: none;
  height: 68px;
  padding: 0 12px;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 9px;
}

.brandName {
  font-size: 21px;
  font-weight: 700;
  letter-spacing: 1px;
  color: var(--color-brand-font);
}

// 矮窗口（如 640×400 默认窗口）：压缩侧栏纵向节奏，避免导航被滚动裁切
@media (max-height: 480px) {
  .brand {
    height: 44px;
    padding: 0 12px;
    gap: 8px;
  }
  .brandName {
    font-size: 16px;
  }
  .controlBar {
    height: 48px;
  }
}

</style>
